package com.orderix.pos

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    private val channelName = "com.orderix.pos/uniffi"
    private lateinit var bridge: OrderixUniffiBridge

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val dbPath = applicationContext.filesDir.resolve("orderix_pos.db").absolutePath
        bridge = OrderixUniffiBridge(dbPath)

        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, channelName)
            .setMethodCallHandler { call, result ->
                try {
                    when (call.method) {
                        "listCatalogJson" -> result.success(bridge.listCatalogJson())
                        "pendingFiscalCount" -> result.success(bridge.pendingFiscalCount())
                        "enqueueReceiptPrint" -> {
                            val printerId = call.argument<String>("printerId") ?: "counter-1"
                            val receiptText = call.argument<String>("receiptText") ?: ""
                            result.success(bridge.enqueueReceiptPrint(printerId, receiptText))
                        }
                        "checkoutI64Bom" -> {
                            val orderId = call.argument<String>("orderId") ?: ""
                            val netSubtotalMinor = (call.argument<Number>("netSubtotalMinor"))?.toLong() ?: 0L
                            val tenderType = call.argument<String>("tenderType") ?: "CASH"
                            val bomItemId = call.argument<String>("bomItemId") ?: ""
                            val bomDeltaMicro = (call.argument<Number>("bomDeltaMicro"))?.toLong() ?: 0L
                            val bomUnitCostMinor = (call.argument<Number>("bomUnitCostMinor"))?.toLong() ?: 0L
                            result.success(
                                bridge.checkoutI64Bom(
                                    orderId,
                                    netSubtotalMinor,
                                    tenderType,
                                    bomItemId,
                                    bomDeltaMicro,
                                    bomUnitCostMinor
                                )
                            )
                        }
                        else -> result.notImplemented()
                    }
                } catch (e: Throwable) {
                    result.error("UNIFFI_ERROR", e.message ?: "Unknown UniFFI error", null)
                }
            }
    }
}
