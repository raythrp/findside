import FindsideCore
import SwiftUI

struct ContentView: View {
    @ObservedObject var model: AppModel

    var body: some View {
        NavigationSplitView {
            SidebarView(model: model)
        } detail: {
            DetailView(model: model)
        }
        .navigationSplitViewStyle(.balanced)
        .sheet(
            isPresented: Binding(
                get: { model.didStart && !model.hasCompletedOnboarding },
                set: { _ in }
            )
        ) {
            OnboardingView(model: model)
                .interactiveDismissDisabled()
        }
        .onAppear {
            GlobalShortcutController.shared.start { model.focusSearch() }
        }
        .onDisappear {
            GlobalShortcutController.shared.stop()
        }
        .onKeyPress(.space) {
            guard model.player == nil, model.pendingFolderRemoval == nil else { return .ignored }
            model.toggleQuickLook()
            return .handled
        }
    }
}
