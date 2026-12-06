import 'dart:convert';
import 'dart:io';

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
  final String id;
  final String sku;
  final String name;
  final int priceMinor;
  final String bomItemId;
  final int bomMicro;
  final int bomUnitCostMinor;

  const _MenuItem({
    required this.id,
    required this.sku,
    required this.name,
    required this.priceMinor,
    required this.bomItemId,
    required this.bomMicro,
    required this.bomUnitCostMinor,
  });

  factory _MenuItem.fromJson(Map<String, dynamic> json) {
    final id = (json['id'] ?? json['sku'] ?? '').toString();
    final sku = (json['sku'] ?? id).toString();
    final rawPriceMinor = json['price_minor'];
    final priceMinor = rawPriceMinor is num
        ? rawPriceMinor.toInt()
        : ((json['price'] is num ? (json['price'] as num).toDouble() : 0.0) * 100).round();
    final rawCostMinor = json['bom_unit_cost_minor'] ?? json['cost_minor'];
    final costMinor = rawCostMinor is num
        ? rawCostMinor.toInt()
        : ((json['cost'] is num ? (json['cost'] as num).toDouble() : 0.0) * 100).round();
    return _MenuItem(
      id: id,
      sku: sku,
      name: (json['name'] ?? sku).toString(),
      priceMinor: priceMinor,
      bomItemId: (json['bom_item_id'] ?? id).toString(),
      bomMicro: json['bom_micro'] is num ? (json['bom_micro'] as num).toInt() : 1000000,
      bomUnitCostMinor: costMinor,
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
  static const _apiBase = String.fromEnvironment(
    'ORDERIX_API_BASE',
    defaultValue: 'http://127.0.0.1:3001',
  );

  List<_MenuItem> _catalog = const [];
  bool _loadingCatalog = true;
  final Map<String, int> _cart = {};
  String _tender = 'CASH';
  String _status = 'Loading live catalog...';
  int _pendingFiscal = 0;

  @override
  void initState() {
    super.initState();
    _loadCatalog();
    _refreshFiscalCount();
  }

  int get _cartTotalMinor {
    var total = 0;
    for (final item in _catalog) {
      total += (_cart[item.id] ?? 0) * item.priceMinor;
    }
    return total;
  }

  Future<List<_MenuItem>> _fetchCatalogFromApi() async {
    final client = HttpClient()..connectionTimeout = const Duration(seconds: 3);
    try {
      final uri = Uri.parse('$_apiBase/api/products');
      final req = await client.getUrl(uri);
      final resp = await req.close();
      if (resp.statusCode != 200) {
        throw HttpException('HTTP ${resp.statusCode}', uri: uri);
      }
      final body = await resp.transform(utf8.decoder).join();
      final decoded = jsonDecode(body);
      final List<dynamic> list = decoded is List
          ? decoded
          : (decoded is Map<String, dynamic> && decoded['products'] is List
              ? decoded['products'] as List<dynamic>
              : const []);
      return list
          .whereType<Map<String, dynamic>>()
          .map(_MenuItem.fromJson)
          .where((item) => item.id.isNotEmpty)
          .toList(growable: false);
    } finally {
      client.close(force: true);
    }
  }

  Future<void> _loadCatalog() async {
    if (mounted) {
      setState(() {
        _loadingCatalog = true;
        _status = 'Syncing live SQLite/API catalog...';
      });
    }

    List<_MenuItem> loaded = const [];
    String sourceLabel = 'SQLite UniFFI';

    try {
      final raw = await _channel.invokeMethod<String>('listCatalogJson');
      if (raw != null && raw.isNotEmpty) {
        final decoded = jsonDecode(raw) as List<dynamic>;
        loaded = decoded
            .whereType<Map<String, dynamic>>()
            .map(_MenuItem.fromJson)
            .where((item) => item.id.isNotEmpty)
            .toList(growable: false);
      }
    } on PlatformException {
      // Host MethodChannel unavailable or failed; fall back to local OrderiX API.
    } on MissingPluginException {
      // Running outside Android/iOS UniFFI host; fall back to local OrderiX API.
    }

    if (loaded.isEmpty) {
      try {
        loaded = await _fetchCatalogFromApi();
        sourceLabel = 'Live API ($_apiBase)';
      } catch (e) {
        if (mounted) {
          setState(() {
            _catalog = const [];
            _loadingCatalog = false;
            _status = 'Catalog unavailable (SQLite empty & API unreachable: $e)';
          });
        }
        return;
      }
    }

    if (mounted) {
      setState(() {
        _catalog = loaded;
        _loadingCatalog = false;
        _status = 'Loaded ${loaded.length} items from $sourceLabel';
      });
    }
  }

  Future<void> _refreshFiscalCount() async {
    try {
      final count = await _channel.invokeMethod<int>('pendingFiscalCount');
      if (mounted && count != null) {
        setState(() => _pendingFiscal = count);
      }
    } on PlatformException {
      // Ignored when running outside native UniFFI host
    } on MissingPluginException {
      // Ignored when running outside native UniFFI host
    }
  }

  Future<void> _checkout() async {
    if (_cartTotalMinor <= 0) {
      setState(() => _status = 'Cart is empty');
      return;
    }

    final selectedItems = _catalog
        .where((i) => (_cart[i.id] ?? 0) > 0)
        .toList(growable: false);
    if (selectedItems.isEmpty) {
      setState(() => _status = 'Cart is empty');
      return;
    }

    final orderBase = 'MOB-${DateTime.now().millisecondsSinceEpoch}';
    final receiptLines = StringBuffer()
      ..writeln('OrderiX v6.0.0')
      ..writeln('Order: $orderBase')
      ..writeln('Tender: $_tender');

    try {
      String? lastResult;
      for (var idx = 0; idx < selectedItems.length; idx++) {
        final item = selectedItems[idx];
        final qty = _cart[item.id] ?? 1;
        final lineSubtotal = item.priceMinor * qty;
        receiptLines.writeln(
          '${item.name} x$qty  ${(lineSubtotal / 100).toStringAsFixed(2)}',
        );
        lastResult = await _channel.invokeMethod<String>('checkoutI64Bom', {
          'orderId': selectedItems.length == 1 ? orderBase : '$orderBase-${idx + 1}',
          'netSubtotalMinor': lineSubtotal,
          'tenderType': _tender,
          'bomItemId': item.bomItemId,
          'bomDeltaMicro': item.bomMicro * qty,
          'bomUnitCostMinor': item.bomUnitCostMinor,
        });
      }

      receiptLines.writeln('Total: ${(_cartTotalMinor / 100).toStringAsFixed(2)}');
      await _channel.invokeMethod<int>('enqueueReceiptPrint', {
        'printerId': 'counter-1',
        'receiptText': receiptLines.toString(),
      });

      if (mounted) {
        setState(() {
          _cart.clear();
          _status = lastResult ?? 'Settled & queued for ESC/POS print';
        });
      }
      await _refreshFiscalCount();
    } on PlatformException catch (e) {
      if (mounted) {
        setState(() => _status = 'FFI error: ${e.message}');
      }
    } on MissingPluginException catch (e) {
      if (mounted) {
        setState(() => _status = 'UniFFI host channel unavailable: ${e.message}');
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('OrderiX Impeller POS v6.0.0'),
        actions: [
          IconButton(
            onPressed: _loadCatalog,
            tooltip: 'Reload live catalog',
            icon: const Icon(Icons.refresh),
          ),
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
            if (_loadingCatalog)
              const Padding(
                padding: EdgeInsets.all(24),
                child: CircularProgressIndicator(),
              )
            else if (_catalog.isEmpty)
              Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  children: [
                    const Text('No active catalog items found in SQLite or API.'),
                    const SizedBox(height: 8),
                    ElevatedButton(
                      onPressed: _loadCatalog,
                      child: const Text('Retry Live Catalog'),
                    ),
                  ],
                ),
              )
            else
              Expanded(
                child: SingleChildScrollView(
                  child: Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: _catalog.map((item) {
                      final qty = _cart[item.id] ?? 0;
                      return ElevatedButton(
                        onPressed: () => setState(() => _cart[item.id] = qty + 1),
                        child: Text(
                          '${item.name} (${(item.priceMinor / 100).toStringAsFixed(2)}) x$qty',
                        ),
                      );
                    }).toList(),
                  ),
                ),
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
