package com.orderix.pos

import uniffi.orderix_uniffi.OrderixMobileKernel

class OrderixUniffiBridge(dbPath: String) {
    private val kernel = OrderixMobileKernel.open(dbPath)

    fun checkoutI64Bom(
        orderId: String,
        netSubtotalMinor: Long,
        tenderType: String,
        bomItemId: String,
        bomDeltaMicro: Long,
        bomUnitCostMinor: Long
    ): String = kernel.checkoutI64Bom(
        orderId,
        netSubtotalMinor,
        tenderType,
        bomItemId,
        bomDeltaMicro,
        bomUnitCostMinor
    )

    fun enqueueReceiptPrint(printerId: String, receiptText: String): Long =
        kernel.enqueueReceiptPrint(printerId, receiptText)

    fun listCatalogJson(): String = kernel.listCatalogJson()

    fun pendingFiscalCount(): Long = kernel.pendingFiscalCount()
}
