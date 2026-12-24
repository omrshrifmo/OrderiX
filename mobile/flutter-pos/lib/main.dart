import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

void main() => runApp(const OrderixImpellerPosApp());

class OrderixImpellerPosApp extends StatefulWidget {
  const OrderixImpellerPosApp({super.key});

  @override
  State<OrderixImpellerPosApp> createState() => _OrderixImpellerPosAppState();
}

class _OrderixImpellerPosAppState extends State<OrderixImpellerPosApp> {
  late bool _isArabic = Platform.localeName.toLowerCase().startsWith('ar');

  void _toggleLanguage() {
    setState(() => _isArabic = !_isArabic);
  }

  @override
  Widget build(BuildContext context) {
    final locale = _isArabic ? const Locale('ar') : const Locale('en');
    return MaterialApp(
      title: _isArabic ? 'نقطة بيع OrderiX v6.4.0' : 'OrderiX POS v6.4.0',
      locale: locale,
      supportedLocales: const [Locale('en'), Locale('ar')],
      theme: ThemeData.dark().copyWith(
        scaffoldBackgroundColor: const Color(0xFF090A0F),
        colorScheme: const ColorScheme.dark(
          primary: Color(0xFF00F0FF),
          secondary: Color(0xFF10B981),
          surface: Color(0xFF121521),
        ),
      ),
      builder: (context, child) {
        return Directionality(
          textDirection: _isArabic ? TextDirection.rtl : TextDirection.ltr,
          child: child ?? const SizedBox.shrink(),
        );
      },
      home: PosCounterScreen(
        isArabic: _isArabic,
        onToggleLanguage: _toggleLanguage,
      ),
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
  final bool isArabic;
  final VoidCallback onToggleLanguage;

  const PosCounterScreen({
    super.key,
    required this.isArabic,
    required this.onToggleLanguage,
  });

  @override
  State<PosCounterScreen> createState() => _PosCounterScreenState();
}

class _PosCounterScreenState extends State<PosCounterScreen> {
  static const _channel = MethodChannel('com.orderix.pos/uniffi');
  static const _defaultApiBase = String.fromEnvironment(
    'ORDERIX_API_BASE',
    defaultValue: 'http://127.0.0.1:3001',
  );
  late String _apiBase = _defaultApiBase;

  List<_MenuItem> _catalog = const [];
  bool _loadingCatalog = true;
  final Map<String, int> _cart = {};
  String _tender = 'CASH';
  String? _status;
  int _pendingFiscal = 0;

  String _tr(String en, String ar) => widget.isArabic ? ar : en;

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
        _status = _tr('Syncing live SQLite/API catalog...', 'جاري مزامنة الأصناف من SQLite / API...');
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
            _status = _tr(
              'Catalog unavailable (SQLite empty & API unreachable: $e)',
              'الأصناف غير متاحة حالياً ($e)',
            );
          });
        }
        return;
      }
    }

    if (mounted) {
      setState(() {
        _catalog = loaded;
        _loadingCatalog = false;
        _status = _tr(
          'Loaded ${loaded.length} items from $sourceLabel',
          'تم تحميل ${loaded.length} صنف من $sourceLabel',
        );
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
      setState(() => _status = _tr('Cart is empty', 'السلة فارغة'));
      return;
    }

    final selectedItems = _catalog
        .where((i) => (_cart[i.id] ?? 0) > 0)
        .toList(growable: false);
    if (selectedItems.isEmpty) {
      setState(() => _status = _tr('Cart is empty', 'السلة فارغة'));
      return;
    }

    final orderBase = 'MOB-${DateTime.now().millisecondsSinceEpoch}';
    final receiptLines = StringBuffer()
      ..writeln('OrderiX v6.4.0')
      ..writeln('${_tr('Order', 'الطلب')}: $orderBase')
      ..writeln('${_tr('Tender', 'الدفع')}: $_tender');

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

      receiptLines.writeln('${_tr('Total', 'الإجمالي')}: ${(_cartTotalMinor / 100).toStringAsFixed(2)}');
      await _channel.invokeMethod<int>('enqueueReceiptPrint', {
        'printerId': 'counter-1',
        'receiptText': receiptLines.toString(),
      });

      if (mounted) {
        setState(() {
          _cart.clear();
          _status = lastResult ?? _tr('Settled & queued for ESC/POS print', 'تم التسوية والإرسال للطباعة');
        });
      }
      await _refreshFiscalCount();
    } on PlatformException catch (e) {
      if (mounted) {
        setState(() => _status = _tr('FFI error: ${e.message}', 'خطأ FFI: ${e.message}'));
      }
    } on MissingPluginException catch (e) {
      if (mounted) {
        setState(() => _status = _tr('UniFFI host channel unavailable: ${e.message}', 'قناة UniFFI غير متاحة: ${e.message}'));
      }
    }
  }

  Future<void> _showHubUrlDialog() async {
    final controller = TextEditingController(text: _apiBase);
    final updated = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text(_tr('LAN Hub URL', 'عنوان السيرفر المحلي')),
        content: TextField(
          controller: controller,
          keyboardType: TextInputType.url,
          decoration: InputDecoration(
            hintText: 'http://192.168.1.10:3001',
            labelText: _tr('POS Hub Address', 'عنوان جهاز الكاشير الرئيسي'),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: Text(_tr('Cancel', 'إلغاء')),
          ),
          ElevatedButton(
            onPressed: () => Navigator.of(ctx).pop(controller.text.trim()),
            child: Text(_tr('Save & Reload', 'حفظ وتحديث')),
          ),
        ],
      ),
    );
    controller.dispose();
    if (updated != null && updated.isNotEmpty) {
      setState(() {
        _apiBase = updated.replaceAll(RegExp(r'/+$'), '');
      });
      await _loadCatalog();
    }
  }

  @override
  Widget build(BuildContext context) {
    final activeStatus = _status ?? _tr('Loading live catalog...', 'جاري تحميل القائمة...');
    return Scaffold(
      appBar: AppBar(
        title: Text(_tr('OrderiX Impeller POS v6.4.0', 'نقطة بيع OrderiX v6.4.0')),
        actions: [
          IconButton(
            onPressed: _showHubUrlDialog,
            tooltip: _tr('Configure LAN Hub URL', 'ضبط عنوان السيرفر المحلي'),
            icon: const Icon(Icons.lan_outlined),
          ),
          TextButton(
            onPressed: widget.onToggleLanguage,
            child: Text(widget.isArabic ? 'EN' : 'العربية'),
          ),
          IconButton(
            onPressed: _loadCatalog,
            tooltip: _tr('Reload live catalog', 'تحديث القائمة'),
            icon: const Icon(Icons.refresh),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 14),
            child: Text('${_tr('Fiscal Queue', 'طابور الإيصال الضريبي')}: $_pendingFiscal'),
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
                    Text(_tr('No active catalog items found in SQLite or API.', 'لا توجد أصناف نشطة في SQLite أو API.')),
                    const SizedBox(height: 8),
                    ElevatedButton(
                      onPressed: _loadCatalog,
                      child: Text(_tr('Retry Live Catalog', 'إعادة المحاولة')),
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
                          '${item.name} (${(item.priceMinor / 100).toStringAsFixed(2)}) ×$qty',
                        ),
                      );
                    }).toList(),
                  ),
                ),
              ),
            const SizedBox(height: 16),
            DropdownButton<String>(
              value: _tender,
              items: [
                DropdownMenuItem(value: 'CASH', child: Text(_tr('CASH', 'نقدي (CASH)'))),
                DropdownMenuItem(value: 'INSTAPAY_QR', child: Text(_tr('INSTAPAY_QR (0% MDR)', 'إنستا باي QR (0% عمولة)'))),
                DropdownMenuItem(value: 'STORED_VALUE', child: Text(_tr('STORED_VALUE (0% MDR)', 'رصيد محفظة (0% عمولة)'))),
              ],
              onChanged: (v) {
                if (v != null) setState(() => _tender = v);
              },
            ),
            const SizedBox(height: 16),
            Text('${_tr('Total', 'الإجمالي')}: ${(_cartTotalMinor / 100).toStringAsFixed(2)}'),
            const SizedBox(height: 8),
            ElevatedButton(
              onPressed: _checkout,
              child: Text(_tr('Checkout (i64 BOM + GL + Fiscal + Print)', 'إتمام الدفع والطباعة')),
            ),
            const SizedBox(height: 12),
            Text(activeStatus, textAlign: TextAlign.center),
          ],
        ),
      ),
    );
  }
}
