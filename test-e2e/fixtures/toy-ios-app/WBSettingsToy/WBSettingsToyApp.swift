import SwiftUI

enum ToyInjectBug {
    case none
    case toggleNotSaved
    case labelWrong

    static var current: ToyInjectBug {
        let args = ProcessInfo.processInfo.arguments
        guard let idx = args.firstIndex(of: "-InjectBug"), idx + 1 < args.count else { return .none }
        switch args[idx + 1].lowercased() {
        case "toggle_not_saved":
            return .toggleNotSaved
        case "label_wrong":
            return .labelWrong
        default:
            return .none
        }
    }
}

@main
struct WBSettingsToyApp: App {
    var body: some Scene {
        WindowGroup {
            ContentView()
        }
    }
}
