#requires -Modules Pester
<#
  These tests execute the real uninstaller functions after dot-sourcing the
  script, while Pester isolates process, registry, and filesystem side effects.
  They run only where Windows PowerShell/PowerShell Core and Pester are
  available; the Node wrapper reports the Windows-runtime limitation elsewhere.
#>

BeforeAll {
  $uninstallerPath = Join-Path $PSScriptRoot '..\scripts\uninstallers\uninstall-windows.ps1'
  . $uninstallerPath
}

Describe 'OrderiX Windows uninstaller' {
  It 'resolves Keep/Delete before looking for a process to terminate' {
    $events = New-Object 'System.Collections.Generic.List[string]'

    Mock Resolve-DataDecision {
      [void]$events.Add('data-decision')
    }
    Mock Get-Process {
      [void]$events.Add('process-lookup')
      @()
    }
    Mock Get-ItemProperty { @() }
    Mock Test-Path { $false }

    $result = Invoke-OrderiXUninstall

    $events.IndexOf('data-decision') | Should -BeLessThan $events.IndexOf('process-lookup')
    $result.PurgeData | Should -BeFalse
    $result.Complete | Should -BeTrue
  }

  It 'asks the app to close gracefully before using force termination' {
    $process = [pscustomobject]@{
      Id                = 4242
      MainWindowHandle  = [IntPtr]1
      CloseCalls        = 0
      IsRunning         = $true
    }
    $process | Add-Member -MemberType ScriptMethod -Name CloseMainWindow -Value {
      $this.CloseCalls++
      $this.IsRunning = $false
      return $true
    }

    Mock Get-Process {
      if ($Name -eq 'OrderiX' -and $process.IsRunning) { return @($process) }
      if ($Id -and $process.IsRunning) { return @($process) }
      return @()
    }
    Mock Get-ItemProperty { @() }
    Mock Test-Path { $false }
    Mock Stop-Process {}

    $result = Invoke-OrderiXUninstall

    $process.CloseCalls | Should -Be 1
    Should -Invoke Stop-Process -Times 0 -Exactly
    $result.Complete | Should -BeTrue
  }

  It 'bounds a hung child uninstaller and continues with manual cleanup' {
    $uninstallerExe = 'C:\OrderiX\uninstall.exe'
    $fallbackInstallPath = 'C:\OrderiX Fixture\Programs\OrderiX'
    $intermediateId = 9899
    $descendantId = 9900
    $lateDescendantId = 9902
    $entry = [pscustomobject]@{
      DisplayName     = 'OrderiX'
      PSChildName     = 'OrderiX'
      PSPath          = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
      InstallLocation = 'C:\OrderiX'
      UninstallString = '"C:\OrderiX\uninstall.exe" /D=C:\OrderiX'
    }
    $child = [pscustomobject]@{ Id = 9898; ExitCode = 0 }
    $child | Add-Member -MemberType ScriptMethod -Name WaitForExit -Value {
      param([int]$Milliseconds)
      Start-Sleep -Milliseconds $Milliseconds
      return $false
    }
    $state = [pscustomobject]@{
      InstallExists       = $true
      RootRunning         = $true
      IntermediateRunning = $false
      DescendantRunning   = $true
      LateDescendantRunning = $true
      TreeCalls           = 0
      RootQueries         = 0
    }
    $oldLocalAppData = $env:LOCALAPPDATA
    $oldChildTimeout = $script:ChildUninstallerTimeoutSeconds

    Mock Get-Process {
      if ($Name) { return @() }
      if ($Id -eq $child.Id -and $state.RootRunning) { return @([pscustomobject]@{ Id = $child.Id }) }
      if ($Id -eq $intermediateId -and $state.IntermediateRunning) { return @([pscustomobject]@{ Id = $intermediateId }) }
      if ($Id -eq $descendantId -and $state.DescendantRunning) { return @([pscustomobject]@{ Id = $descendantId }) }
      if ($Id -eq $lateDescendantId -and $state.LateDescendantRunning) { return @([pscustomobject]@{ Id = $lateDescendantId }) }
      return @()
    }
    Mock Get-ItemProperty { return @($entry) }
    Mock Test-Path {
      if ($LiteralPath -eq $uninstallerExe) { return $true }
      if ($LiteralPath -eq $fallbackInstallPath) { return $state.InstallExists }
      return $false
    }
    Mock Start-Process { $child }
    Mock Stop-Process {
      if ($Id -eq $child.Id) { $state.RootRunning = $false }
      if ($Id -eq $descendantId) { $state.DescendantRunning = $false }
      if ($Id -eq $lateDescendantId) { $state.LateDescendantRunning = $false }
    }
    Mock Remove-Item {
      if ($LiteralPath -eq $fallbackInstallPath) { $state.InstallExists = $false }
    }
    Mock Get-CimInstance {
      if ($Filter) {
        $state.RootQueries++
        if ($Filter -eq "ParentProcessId = $($child.Id)" -and $state.RootQueries -eq 1) {
          return @([pscustomobject]@{ ProcessId = $intermediateId })
        }
        return @()
      }
      $state.TreeCalls++
      if ($state.TreeCalls -eq 1) {
        return @([pscustomobject]@{ ProcessId = $intermediateId; ParentProcessId = $child.Id })
      }
      $processes = @([pscustomobject]@{ ProcessId = $descendantId; ParentProcessId = $intermediateId })
      if ($state.TreeCalls -ge 4) {
        $processes += [pscustomobject]@{ ProcessId = $lateDescendantId; ParentProcessId = $child.Id }
      }
      return $processes
    }

    try {
      $env:LOCALAPPDATA = 'C:\OrderiX Fixture'
      $script:ChildUninstallerTimeoutSeconds = 1

      $result = Invoke-OrderiXUninstall

      $result.Complete | Should -BeFalse
      ($result.Issues -join "`n") | Should -Match 'did not exit within'
      $state.InstallExists | Should -BeFalse
      Should -Invoke Stop-Process -Times 1 -Exactly -ParameterFilter { $Id -eq 9898 -and $Force }
      Should -Invoke Stop-Process -Times 1 -Exactly -ParameterFilter { $Id -eq $descendantId -and $Force }
      Should -Invoke Stop-Process -Times 1 -Exactly -ParameterFilter { $Id -eq $lateDescendantId -and $Force }
      Should -Invoke Remove-Item -Times 1 -Exactly -ParameterFilter { $LiteralPath -eq $fallbackInstallPath }
      Should -Invoke Start-Process -Times 1 -Exactly -ParameterFilter { $PassThru -and -not $Wait }
    } finally {
      $env:LOCALAPPDATA = $oldLocalAppData
      $script:ChildUninstallerTimeoutSeconds = $oldChildTimeout
    }
  }

  It 'blocks cleanup when child process inspection times out' {
    $uninstallerExe = 'C:\OrderiX\uninstall.exe'
    $entry = [pscustomobject]@{
      DisplayName     = 'OrderiX'
      PSChildName     = 'OrderiX'
      PSPath          = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
      InstallLocation = 'C:\OrderiX'
      UninstallString = '"C:\OrderiX\uninstall.exe"'
    }
    $child = [pscustomobject]@{ Id = 9901; ExitCode = 0 }
    $child | Add-Member -MemberType ScriptMethod -Name WaitForExit -Value {
      param([int]$Milliseconds)
      return $true
    }

    Mock Get-Process { @() }
    Mock Get-ItemProperty { @($entry) }
    Mock Test-Path {
      return ($LiteralPath -eq $uninstallerExe)
    }
    Mock Start-Process { $child }
    Mock Get-CimInstance { throw 'WMI operation timed out' }
    Mock Remove-Item {}

    $result = Invoke-OrderiXUninstall

    $result.Complete | Should -BeFalse
    ($result.Issues -join "`n") | Should -Match 'could not inspect child processes'
    Should -Invoke Remove-Item -Times 0 -Exactly
  }

  It 'rejects a process tree snapshot that completes after its deadline' {
    $oldInspectionFailed = $script:ChildProcessInspectionFailed
    $oldCleanupComplete = $script:CleanupComplete
    $oldCleanupIssues = $script:CleanupIssues
    $state = [pscustomobject]@{ CimCalls = 0 }
    try {
      $script:ChildProcessInspectionFailed = $false
      $script:CleanupComplete = $true
      $script:CleanupIssues = New-Object 'System.Collections.Generic.List[string]'

      Mock Get-CimInstance {
        $state.CimCalls++
        Start-Sleep -Milliseconds 1100
        return @([pscustomobject]@{ ProcessId = 9902; ParentProcessId = 9901 })
      }

      $result = Get-ProcessTreeIds @(9901) ([DateTime]::UtcNow.AddMilliseconds(1000))

      $result | Should -Be $null
      $state.CimCalls | Should -Be 1
      $script:ChildProcessInspectionFailed | Should -BeTrue
      $script:CleanupComplete | Should -BeFalse
      ($script:CleanupIssues -join "`n") | Should -Match 'within the bounded wait'
    } finally {
      $script:ChildProcessInspectionFailed = $oldInspectionFailed
      $script:CleanupComplete = $oldCleanupComplete
      $script:CleanupIssues = $oldCleanupIssues
    }
  }

  It 'reports partial cleanup when a completed child exit code cannot be read' {
    $uninstallerExe = 'C:\OrderiX\uninstall.exe'
    $entry = [pscustomobject]@{
      DisplayName     = 'OrderiX'
      PSChildName     = 'OrderiX'
      PSPath          = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
      InstallLocation = 'C:\OrderiX'
      UninstallString = '"C:\OrderiX\uninstall.exe"'
    }
    $child = [pscustomobject]@{ Id = 9899 }
    $child | Add-Member -MemberType ScriptMethod -Name WaitForExit -Value {
      param([int]$Milliseconds)
      return $true
    }
    $child | Add-Member -MemberType ScriptProperty -Name ExitCode -Value {
      throw 'exit code unavailable'
    }

    Mock Get-Process { @() }
    Mock Get-ItemProperty { @($entry) }
    Mock Test-Path {
      return ($LiteralPath -eq $uninstallerExe)
    }
    Mock Start-Process { $child }
    Mock Get-CimInstance { return @() }

    $result = Invoke-OrderiXUninstall

    $result.Complete | Should -BeFalse
    ($result.Issues -join "`n") | Should -Match "could not verify the app's own uninstaller exit code"
  }

  It 'returns an incomplete result when a locked path remains after bounded retries' {
    $oldRemovalAttempts = $script:RemovalAttempts
    $oldRetryDelay = $script:RemovalRetryDelayMilliseconds
    try {
      $script:CleanupComplete = $true
      $script:CleanupIssues = New-Object 'System.Collections.Generic.List[string]'
      $script:DryRun = $false
      $script:RemovalAttempts = 2
      $script:RemovalRetryDelayMilliseconds = 0

      Mock Confirm-NoActiveUninstallWork { $true }
      Mock Test-Path { $true }
      Mock Remove-Item { throw 'file is locked' }
      Mock Start-Sleep {}

      $result = Invoke-Removal 'C:\OrderiX' 'install directory'

      $result.Complete | Should -BeFalse
      $script:CleanupComplete | Should -BeFalse
      ($script:CleanupIssues -join "`n") | Should -Match 'file is locked'
    } finally {
      $script:RemovalAttempts = $oldRemovalAttempts
      $script:RemovalRetryDelayMilliseconds = $oldRetryDelay
    }
  }

  It 'returns an incomplete result when registry deletion fails or remains present' {
    $script:CleanupComplete = $true
    $script:CleanupIssues = New-Object 'System.Collections.Generic.List[string]'
    $script:DryRun = $false
    $entry = [pscustomobject]@{
      PSChildName = 'OrderiX'
      PSPath      = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
    }

    Mock Confirm-NoActiveUninstallWork { $true }
    Mock Test-Path { $true }
    Mock Remove-Item { throw 'access denied' }
    $result = Invoke-RegistryRemoval $entry

    $result | Should -BeFalse
    $script:CleanupComplete | Should -BeFalse
    ($script:CleanupIssues -join "`n") | Should -Match 'access denied'
  }

  It 'returns an incomplete result when registry deletion is a no-op' {
    $script:CleanupComplete = $true
    $script:CleanupIssues = New-Object 'System.Collections.Generic.List[string]'
    $script:DryRun = $false
    $entry = [pscustomobject]@{
      PSChildName = 'OrderiX'
      PSPath      = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
    }

    Mock Confirm-NoActiveUninstallWork { $true }
    Mock Test-Path { $true }
    Mock Remove-Item {}
    $result = Invoke-RegistryRemoval $entry

    $result | Should -BeFalse
    $script:CleanupComplete | Should -BeFalse
    ($script:CleanupIssues -join "`n") | Should -Match 'could NOT fully remove registry uninstall entry'
    Should -Invoke Remove-Item -Times 1 -Exactly -ParameterFilter { $LiteralPath -eq $entry.PSPath -and $Recurse -and $Force }
  }

  It 'skips purge when OrderiX cannot be confirmed stopped' {
    $entry = [pscustomobject]@{
      DisplayName     = 'OrderiX'
      PSChildName     = 'OrderiX'
      PSPath          = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
      InstallLocation = ''
      UninstallString = ''
    }

    Mock Get-Process {
      if ($Name -eq 'OrderiX') { return @([pscustomobject]@{ Id = 7777; MainWindowHandle = [IntPtr]0 }) }
      return @()
    }
    Mock Get-ItemProperty { @($entry) }
    Mock Test-Path { $false }
    Mock Remove-Item {}

    $result = Invoke-OrderiXUninstall -PurgeData

    $result.Complete | Should -BeFalse
    ($result.Issues -join "`n") | Should -Match 'still running'
    Should -Invoke Remove-Item -Times 0 -Exactly
  }

  It 'keeps readable registry results when another uninstall root is inaccessible' {
    $readableEntry = [pscustomobject]@{
      DisplayName     = 'OrderiX'
      PSChildName     = 'OrderiX'
      PSPath          = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
      InstallLocation = ''
      UninstallString = ''
    }
    $state = [pscustomobject]@{ RegistryExists = $true }

    Mock Get-Process { @() }
    Mock Get-ItemProperty {
      if ($Path -like 'HKCU:*') { throw 'access denied to HKCU' }
      return @($readableEntry)
    }
    Mock Test-Path {
      if ($LiteralPath -eq $readableEntry.PSPath) { return $state.RegistryExists }
      return $false
    }
    Mock Remove-Item {
      if ($LiteralPath -eq $readableEntry.PSPath) { $state.RegistryExists = $false }
    }

    $result = Invoke-OrderiXUninstall

    $result.Complete | Should -BeFalse
    ($result.Issues -join "`n") | Should -Match 'HKCU:.*access denied to HKCU'
    $state.RegistryExists | Should -BeFalse
    Should -Invoke Remove-Item -Times 1 -Exactly -ParameterFilter { $LiteralPath -eq $readableEntry.PSPath -and $Recurse -and $Force }
    Should -Invoke Get-ItemProperty -Times 3 -Exactly
  }

  It 'processes and verifies every matching registry installation entry' {
    $firstInstallPath = 'C:\OrderiX First'
    $secondInstallPath = 'C:\OrderiX Second'
    $firstUninstaller = 'C:\OrderiX First\uninstall.exe'
    $secondUninstaller = 'C:\OrderiX Second\uninstall.exe'
    $testEntries = @(
      [pscustomobject]@{
        DisplayName     = 'OrderiX'
        PSChildName     = 'OrderiXFirst'
        PSPath          = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiXFirst'
        InstallLocation = $firstInstallPath
        UninstallString = "`"$firstUninstaller`""
      }
      [pscustomobject]@{
        DisplayName     = 'Flo Cafe'
        PSChildName     = 'FloCafeSecond'
        PSPath          = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\FloCafeSecond'
        InstallLocation = $secondInstallPath
        UninstallString = "`"$secondUninstaller`""
      }
    )
    $testChildren = @(
      [pscustomobject]@{ Id = 9910; ExitCode = 0 }
      [pscustomobject]@{ Id = 9911; ExitCode = 0 }
    )
    foreach ($child in $testChildren) {
      $child | Add-Member -MemberType ScriptMethod -Name WaitForExit -Value {
        param([int]$Milliseconds)
        return $true
      }
    }
    $state = [pscustomobject]@{
      ProcessedRegistryPaths = New-Object 'System.Collections.Generic.List[string]'
    }

    Mock Get-Process { return @() }
    Mock Get-ItemProperty { return $testEntries }
    Mock Test-Path {
      if ($LiteralPath -eq $firstUninstaller -or $LiteralPath -eq $secondUninstaller) { return $true }
      return $false
    }
    Mock Start-Process {
      if ($FilePath -eq $firstUninstaller) { return $testChildren[0] }
      if ($FilePath -eq $secondUninstaller) { return $testChildren[1] }
      throw "unexpected uninstaller $FilePath"
    }
    Mock Get-CimInstance { return @() }
    Mock Invoke-RegistryRemoval {
      [void]$state.ProcessedRegistryPaths.Add([string]$entry.PSPath)
      return $true
    }

    $result = Invoke-OrderiXUninstall

    $result.Complete | Should -BeTrue
    Should -Invoke Start-Process -Times 2 -Exactly
    $state.ProcessedRegistryPaths.Count | Should -Be 2
    ($state.ProcessedRegistryPaths -contains $testEntries[0].PSPath) | Should -BeTrue
    ($state.ProcessedRegistryPaths -contains $testEntries[1].PSPath) | Should -BeTrue
    $result.Issues.Count | Should -Be 0
  }

  It 'does not launch an uninstaller outside a known install location' {
    $outsideExe = 'C:\Users\attacker\uninstall.exe'
    $entry = [pscustomobject]@{
      DisplayName     = 'OrderiX'
      PSChildName     = 'OrderiX'
      PSPath          = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OrderiX'
      InstallLocation = 'C:\Program Files\OrderiX'
      UninstallString = "`"$outsideExe`""
    }

    Mock Get-Process { @() }
    Mock Get-ItemProperty { @($entry) }
    Mock Test-Path {
      return ($LiteralPath -eq $outsideExe)
    }
    Mock Start-Process {}
    Mock Remove-Item {}
    Mock Invoke-RegistryRemoval { $true }

    $result = Invoke-OrderiXUninstall

    $result.Complete | Should -BeTrue
    Should -Invoke Start-Process -Times 0 -Exactly
  }
}
