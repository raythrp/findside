import AppKit
import PDFKit
import SwiftUI

/// Native in-app PDF viewer opened at a matching `page N` source location.
struct PDFPageSheet: View {
    let document: DocumentPageState
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "doc.richtext")
                VStack(alignment: .leading, spacing: 1) {
                    Text(document.title).lineLimit(1).truncationMode(.middle)
                    Text("Page \(document.pageNumber)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Open in Default App") {
                    NSWorkspace.shared.open(document.url)
                }
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            Divider()
            PDFKitPageView(url: document.url, pageNumber: document.pageNumber)
                .frame(minWidth: 620, minHeight: 520)
        }
        .frame(minWidth: 620, minHeight: 580)
    }
}

struct PDFKitPageView: NSViewRepresentable {
    let url: URL
    let pageNumber: Int

    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.displayMode = .singlePage
        view.displaysPageBreaks = false
        updateNSView(view, context: context)
        return view
    }

    func updateNSView(_ view: PDFView, context: Context) {
        if view.document?.documentURL != url {
            view.document = PDFDocument(url: url)
        }
        view.autoScales = true
        view.displayMode = .singlePage
        goToMatchingPage(view)
    }

    private func goToMatchingPage(_ view: PDFView) {
        guard let document = view.document, document.pageCount > 0 else { return }
        let index = min(max(0, pageNumber - 1), document.pageCount - 1)
        if let page = document.page(at: index) {
            view.go(to: page)
        }
    }
}
