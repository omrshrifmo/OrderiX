import Foundation
import SwiftUI

public final class OrderixIosBridge {
    private let kernel: OrderixMobileKernel

    public init(dbPath: String) throws {
        self.kernel = try OrderixMobileKernel.open(dbPath: dbPath)
    }

    public func checkout(
        orderId: String,
        netSubtotalMinor: Int64,
        tenderType: String,
        bomItemId: String,
        bomDeltaMicro: Int64,
        bomUnitCostMinor: Int64
    ) throws -> String {
        try kernel.checkoutI64Bom(
            orderId: orderId,
            netSubtotalMinor: netSubtotalMinor,
            tenderType: tenderType,
            bomItemId: bomItemId,
            bomDeltaMicro: bomDeltaMicro,
            bomUnitCostMinor: bomUnitCostMinor
        )
    }
}
