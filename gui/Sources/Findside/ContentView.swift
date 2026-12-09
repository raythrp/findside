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
        .inspector(isPresented: $model.showInspector) {
            ResultInspector(model: model)
                .inspectorColumnWidth(min: 240, ideal: 300, max: 420)
        }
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
    }
}
