import Foundation
import SwiftUI

public struct OrderixCatalogItem: Identifiable, Decodable {
    public let id: String
    public let sku: String
    public let name: String
    public let price_minor: Int64
    public let bom_item_id: String
    public let bom_micro: Int64
    public let bom_unit_cost_minor: Int64
}

public final class OrderixIosBridge {
    private let kernel: OrderixMobileKernel

    public init(dbPath: String) throws {
        self.kernel = try OrderixMobileKernel.open(dbPath: dbPath)
    }

    public func listCatalog() throws -> [OrderixCatalogItem] {
        let json = try kernel.listCatalogJson()
        let data = Data(json.utf8)
        return try JSONDecoder().decode([OrderixCatalogItem].self, from: data)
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

    public func enqueuePrint(printerId: String, receiptText: String) throws -> Int64 {
        try kernel.enqueueReceiptPrint(printerId: printerId, receiptText: receiptText)
    }

    public func pendingFiscalCount() throws -> Int64 {
        try kernel.pendingFiscalCount()
    }
}

#if os(iOS)
@main
struct OrderixIosPosMainApp: App {
    @AppStorage("orderix_mobile_lang") private var appLang: String =
        Locale.current.languageCode == "ar" ? "ar" : "en"

    var body: some Scene {
        WindowGroup {
            OrderixPosRootView(appLang: $appLang)
                .environment(\.locale, Locale(identifier: appLang == "ar" ? "ar_SA" : "en_US"))
                .environment(\.layoutDirection, appLang == "ar" ? .rightToLeft : .leftToRight)
        }
    }
}

struct OrderixPosRootView: View {
    @Binding var appLang: String
    @State private var bridge: OrderixIosBridge?
    @State private var catalog: [OrderixCatalogItem] = []
    @State private var pendingFiscal: Int64 = 0
    @State private var statusText: String = ""

    private var isArabic: Bool { appLang == "ar" }
    private func tr(_ en: String, _ ar: String) -> String { isArabic ? ar : en }

    var body: some View {
        NavigationView {
            VStack(spacing: 12) {
                HStack {
                    Text("\(tr("Fiscal Queue", "طابور الإيصال الضريبي")): \(pendingFiscal)")
                        .font(.subheadline)
                        .foregroundColor(.secondary)
                    Spacer()
                    Button(isArabic ? "EN" : "العربية") {
                        appLang = isArabic ? "en" : "ar"
                    }
                    Button(tr("Reload", "تحديث")) { loadKernel() }
                }
                .padding(.horizontal)

                if catalog.isEmpty {
                    Text(statusText.isEmpty ? tr("Initializing SQLite WAL kernel...", "جاري تهيئة نواة SQLite WAL...") : statusText)
                        .font(.footnote)
                        .foregroundColor(.secondary)
                        .padding()
                } else {
                    List(catalog) { item in
                        HStack {
                            VStack(alignment: .leading) {
                                Text(item.name).font(.headline)
                                Text(item.sku).font(.caption).foregroundColor(.secondary)
                            }
                            Spacer()
                            Button(String(format: "%.2f", Double(item.price_minor) / 100.0)) {
                                checkoutItem(item)
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    }
                }
                Text(statusText)
                    .font(.caption)
                    .padding(.bottom, 8)
            }
            .navigationTitle(tr("نقطة بيع OrderiX v6.1.0", "نقطة بيع OrderiX v6.1.0"))
            .onAppear(perform: loadKernel)
        }
    }

    private func loadKernel() {
        do {
            let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first!
            let dbPath = docs.appendingPathComponent("orderix_pos.db").path
            let b = try bridge ?? OrderixIosBridge(dbPath: dbPath)
            bridge = b
            catalog = try b.listCatalog()
            pendingFiscal = try b.pendingFiscalCount()
            statusText = tr("Ready (\(catalog.count) items)", "جاهز (\(catalog.count) صنف)")
        } catch {
            statusText = tr("Kernel error: \(error.localizedDescription)", "خطأ في النواة: \(error.localizedDescription)")
        }
    }

    private func checkoutItem(_ item: OrderixCatalogItem) {
        guard let b = bridge else { return }
        do {
            let orderId = "IOS-\(Int(Date().timeIntervalSince1970 * 1000))"
            let res = try b.checkout(
                orderId: orderId,
                netSubtotalMinor: item.price_minor,
                tenderType: "CASH",
                bomItemId: item.bom_item_id,
                bomDeltaMicro: item.bom_micro,
                bomUnitCostMinor: item.bom_unit_cost_minor
            )
            _ = try b.enqueuePrint(
                printerId: "counter-1",
                receiptText: "OrderiX iOS\n\(item.name)\n\(tr("Total", "الإجمالي")): \(String(format: "%.2f", Double(item.price_minor) / 100.0))\n"
            )
            pendingFiscal = try b.pendingFiscalCount()
            statusText = res
        } catch {
            statusText = tr("Checkout error: \(error.localizedDescription)", "خطأ في الدفع: \(error.localizedDescription)")
        }
    }
}
#endif
