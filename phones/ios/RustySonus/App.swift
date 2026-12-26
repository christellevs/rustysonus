import SwiftUI

@main
struct RustySonusApp: App {
    @StateObject private var model = Model()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let room = model.view.room {
                    RoomScreen(room: room, offered: model.view.offered)
                } else {
                    JoinScreen()
                }
            }
            .environmentObject(model)
            .foregroundStyle(Color.ink)
            .background(Color.white)
            .tint(.ink)
            .preferredColorScheme(.light)
            .onOpenURL { Core.ask("look", ["text": $0.absoluteString]) }
            .onChange(of: phase) { _, now in model.watch(now != .background) }
            .onAppear { model.watch(true) }
        }
    }
}
