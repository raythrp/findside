import AppKit
import QuickLook
import QuickLookUI
import SwiftUI

/// Finder-style Quick Look via the shared native QLPreviewPanel.
final class QuickLookPresenter: NSObject, QLPreviewPanelDataSource {
    static let shared = QuickLookPresenter()

    private var items: [NSURL] = []

    var isVisible: Bool {
        QLPreviewPanel.shared()?.isVisible ?? false
    }

    func toggle(urls: [URL], index: Int) {
        if isVisible {
            QLPreviewPanel.shared()?.orderOut(nil)
        } else {
            present(urls: urls, index: index)
        }
    }

    func present(urls: [URL], index: Int) {
        guard !urls.isEmpty else { return }
        items = urls.map { $0 as NSURL }

        guard let panel = QLPreviewPanel.shared() else { return }
        panel.dataSource = self
        panel.reloadData()
        panel.currentPreviewItemIndex = min(max(0, index), items.count - 1)

        // Make sure AppKit can present and refresh the shared panel.
        NSApp?.activate(ignoringOtherApps: true)
        panel.orderFrontRegardless()
        panel.makeKeyAndOrderFront(nil)
        panel.orderFront(nil)
        panel.reloadData()
        panel.updateController()
    }

    func hide() {
        QLPreviewPanel.shared()?.orderOut(nil)
    }

    // MARK: QLPreviewPanelDataSource

    func numberOfPreviewItems(in panel: QLPreviewPanel) -> Int {
        items.count
    }

    func previewPanel(_ panel: QLPreviewPanel, previewItemAt index: Int) -> QLPreviewItem {
        items[index]
    }
}

/// Transparent native overlay for macOS Force Click / deep click.
/// Single-click selection and double-click opening are left to `List`.
struct DeepClickOverlay: NSViewRepresentable {
    let onDeepClick: () -> Void

    func makeNSView(context: Context) -> DeepClickNSView {
        let view = DeepClickNSView()
        view.onDeepClick = onDeepClick
        return view
    }

    func updateNSView(_ nsView: DeepClickNSView, context: Context) {
        nsView.onDeepClick = onDeepClick
    }

    func makeCoordinator() -> Void {}
}

final class DeepClickNSView: NSView {
    var onDeepClick: (() -> Void)?
    private var didFire = false

    override var acceptsFirstResponder: Bool { false }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        // macOS trackpad Force Click / deep click.
        pressureConfiguration = NSPressureConfiguration(pressureBehavior: .primaryDeepClick)
    }

    override func mouseDown(with event: NSEvent) {
        didFire = false
        // Do not consume; forward so `List` selection still receives this click.
        nextResponder?.mouseDown(with: event)
    }

    override func mouseUp(with event: NSEvent) {
        didFire = false
        nextResponder?.mouseUp(with: event)
    }

    override func mouseDragged(with event: NSEvent) {
        nextResponder?.mouseDragged(with: event)
    }

    override func pressureChange(with event: NSEvent) {
        // Full pressure is the deep-click stage.
        if event.pressure >= 1.0 && !didFire {
            didFire = true
            onDeepClick?()
        }
        super.pressureChange(with: event)
    }

    // Transparent overlay; single clicks are forwarded above.
    override func hitTest(_ point: NSPoint) -> NSView? {
        bounds.contains(point) ? self : nil
    }
}
