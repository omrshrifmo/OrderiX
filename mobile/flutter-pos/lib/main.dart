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

class _MenuItem {
  final String sku;
  final String name;
  final int priceMinor;
  final int bomMicro;

  const _MenuItem(this.sku, this.name, this.priceMinor, this.bomMicro);
}

class PosCounterScreen extends StatefulWidget {
  const PosCounterScreen({super.key});

  @override
  State<PosCounterScreen> createState() => _PosCounterScreenState();
}

class _PosCounterScreenState extends State<PosCounterScreen> {
  static const _channel = MethodChannel('com.orderix.pos/uniffi');
  static const _catalog = <_MenuItem>[
    _MenuItem('beans', 'Espresso', 4500, 18000),
    _MenuItem('milk', 'Flat White', 6500, 22000),
    _MenuItem('flour', 'Croissant', 5500, 80000),
    _MenuItem('water', 'Sparkling Water', 2500, 1000000),
  ];

  final Map<String, int> _cart = {};
  String _tender = 'CASH';
  String _status = 'Ready (Offline SQLite WAL)';
  int _pendingFiscal = 0;

  int get _cartTotalMinor {
    var total = 0;
    for (final item in _catalog) {
      total += (_cart[item.sku] ?? 0) * item.priceMinor;
    }
    return total;
  }

  Future<void> _refreshFiscalCount() async {
    try {
      final count = await _channel.invokeMethod<int>('pendingFiscalCount');
      if (mounted && count != null) {
        setState(() => _pendingFiscal = count);
      }
    } on PlatformException {
      // Ignored when running outside Android host
    }
  }

  Future<void> _checkout() async {
    if (_cartTotalMinor <= 0) {
      setState(() => _status = 'Cart is empty');
      return;
    }
    final firstItem = _catalog.firstWhere(
      (i) => (_cart[i.sku] ?? 0) > 0,
      orElse: () => _catalog.first,
    );
    final qty = _cart[firstItem.sku] ?? 1;
    try {
      final res = await _channel.invokeMethod<String>('checkoutI64Bom', {
        'orderId': 'MOB-${DateTime.now().millisecondsSinceEpoch}',
        'netSubtotalMinor': _cartTotalMinor,
        'tenderType': _tender,
        'bomItemId': firstItem.sku,
        'bomDeltaMicro': firstItem.bomMicro * qty,
        'bomUnitCostMinor': 50000,
      });
      await _channel.invokeMethod<int>('enqueueReceiptPrint', {
        'printerId': 'counter-1',
        'receiptText': 'OrderiX v6.0.0\nTender: $_tender\nTotal: ${(_cartTotalMinor / 100).toStringAsFixed(2)}\n',
      });
      setState(() {
        _cart.clear();
        _status = res ?? 'Settled & queued for ESC/POS print';
      });
      await _refreshFiscalCount();
    } on PlatformException catch (e) {
      setState(() => _status = 'FFI error: ${e.message}');
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('OrderiX Impeller POS v6.0.0'),
        actions: [
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 14),
            child: Text('Fiscal Queue: $_pendingFiscal'),
          ),
        ],
      ),
      body: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          children: [
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: _catalog.map((item) {
                final qty = _cart[item.sku] ?? 0;
                return ElevatedButton(
                  onPressed: () => setState(() => _cart[item.sku] = qty + 1),
                  child: Text('${item.name} (${(item.priceMinor / 100).toStringAsFixed(2)}) x$qty'),
                );
              }).toList(),
            ),
            const SizedBox(height: 16),
            DropdownButton<String>(
              value: _tender,
              items: const [
                DropdownMenuItem(value: 'CASH', child: Text('CASH')),
                DropdownMenuItem(value: 'INSTAPAY_QR', child: Text('INSTAPAY_QR (0% MDR)')),
                DropdownMenuItem(value: 'STORED_VALUE', child: Text('STORED_VALUE (0% MDR)')),
              ],
              onChanged: (v) {
                if (v != null) setState(() => _tender = v);
              },
            ),
            const SizedBox(height: 16),
            Text('Total: ${(_cartTotalMinor / 100).toStringAsFixed(2)}'),
            const SizedBox(height: 8),
            ElevatedButton(
              onPressed: _checkout,
              child: const Text('Checkout (i64 BOM + GL + Fiscal + Print)'),
            ),
            const SizedBox(height: 12),
            Text(_status, textAlign: TextAlign.center),
          ],
        ),
      ),
    );
  }
}
