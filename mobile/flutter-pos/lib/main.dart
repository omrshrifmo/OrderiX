import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

void main() => runApp(const OrderixImpellerPosApp());

class OrderixImpellerPosApp extends StatelessWidget {
  const OrderixImpellerPosApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'OrderiX POS v6.0.0',
      theme: ThemeData.dark().copyWith(
        scaffoldBackgroundColor: const Color(0xFF090A0F),
        colorScheme: const ColorScheme.dark(
          primary: Color(0xFF00F0FF),
          secondary: Color(0xFF10B981),
          surface: Color(0xFF121521),
        ),
      ),
      home: const PosCounterScreen(),
    );
  }
}

class PosCounterScreen extends StatefulWidget {
  const PosCounterScreen({super.key});

  @override
  State<PosCounterScreen> createState() => _PosCounterScreenState();
}

class _PosCounterScreenState extends State<PosCounterScreen> {
  static const _channel = MethodChannel('com.orderix.pos/uniffi');
  String _status = 'Ready (Offline SQLite WAL)';

  Future<void> _checkoutSample() async {
    try {
      final res = await _channel.invokeMethod<String>('checkoutI64Bom', {
        'orderId': 'MOB-${DateTime.now().millisecondsSinceEpoch}',
        'netSubtotalMinor': 5000,
        'tenderType': 'CASH',
        'bomItemId': 'beans',
        'bomDeltaMicro': 18000,
        'bomUnitCostMinor': 50000,
      });
      setState(() => _status = res ?? 'ok');
    } on PlatformException catch (e) {
      setState(() => _status = 'FFI error: ${e.message}');
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('OrderiX Impeller POS v6.0.0')),
      body: Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(_status, textAlign: TextAlign.center),
            const SizedBox(height: 16),
            ElevatedButton(
              onPressed: _checkoutSample,
              child: const Text('Checkout (i64 BOM + GL + Fiscal)'),
            ),
          ],
        ),
      ),
    );
  }
}
