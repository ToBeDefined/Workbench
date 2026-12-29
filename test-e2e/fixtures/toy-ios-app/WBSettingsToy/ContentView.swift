import SwiftUI

private let kToggleKey = "toggle_persist"

struct ContentView: View {
    @State private var toggleOn: Bool = false
    @State private var counter: Int = 0
    @State private var loaded: Bool = false
    private let injectBug = ToyInjectBug.current

    private var statusText: String {
        if injectBug == .labelWrong {
            return "STATUS_WRONG_LABEL"
        }
        return toggleOn ? "STATUS_ON" : "STATUS_OFF"
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 24) {
                Text("WBSettingsToy")
                    .font(.headline)

                Toggle("toggle_persist", isOn: $toggleOn)
                    .accessibilityIdentifier("toggle_persist")
                    .padding(.horizontal, 24)

                Text(statusText)
                    .font(.body.monospaced())
                    .accessibilityIdentifier("label_status")

                Button("counter_increment") {
                    counter += 1
                }
                .accessibilityIdentifier("counter_increment")

                Text("count=\(counter)")
                    .accessibilityIdentifier("counter_value")

                NavigationLink(destination: DetailView()) {
                    Text("nav_detail")
                }
                .accessibilityIdentifier("nav_detail")

                Spacer()
            }
            .padding(.top, 32)
            .onAppear {
                if !loaded {
                    let saved = UserDefaults.standard.bool(forKey: kToggleKey)
                    toggleOn = saved
                    loaded = true
                }
            }
            .onChange(of: toggleOn) { _ in
                guard loaded else { return }
                if injectBug != .toggleNotSaved {
                    UserDefaults.standard.set(toggleOn, forKey: kToggleKey)
                    UserDefaults.standard.synchronize()
                }
            }
        }
    }
}

struct DetailView: View {
    var body: some View {
        VStack {
            Text("DETAIL_OK")
                .font(.title2.bold())
                .accessibilityIdentifier("detail_ok")
                .accessibilityLabel("DETAIL_OK")
        }
        .navigationTitle("Detail")
    }
}
