import AVFAudio
import SwiftUI

@MainActor
final class Model: ObservableObject {
    @Published var view = Snapshot()
    @Published var busy = false
    private var speakers: Bool?
    private var polling: Task<Void, Never>?

    init() {
        Core.open()
        NotificationCenter.default.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.tellRoute() }
        }
    }

    func watch(_ on: Bool) {
        polling?.cancel()
        guard on else { return }
        polling = Task {
            while !Task.isCancelled {
                if let now = await Core.read(), now != view { view = now }
                try? await Task.sleep(for: .milliseconds(80))
            }
        }
    }

    /// Starts or joins a room, asking for the microphone the first time.
    func enter(_ what: String, _ with: [String: Any] = [:]) {
        busy = true
        Task {
            let mic = await AVAudioApplication.requestRecordPermission()
            useSound()
            var all = with
            all["mic"] = mic
            Core.ask(what, all)
            if let now = await Core.read() { view = now }
            busy = false
            UIApplication.shared.isIdleTimerDisabled = view.room != nil
        }
    }

    func testSound() {
        busy = true
        Task {
            let mic = await AVAudioApplication.requestRecordPermission()
            useSound()
            Core.ask("check", ["mic": mic])
            if let now = await Core.read() { view = now }
            busy = false
        }
    }

    func leave() {
        Core.ask("leave")
        UIApplication.shared.isIdleTimerDisabled = false
        Task {
            _ = await Core.read()
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    func allowMicrophone() {
        if AVAudioApplication.shared.recordPermission == .undetermined {
            Task { Core.ask("mic", ["on": await AVAudioApplication.requestRecordPermission()]) }
        } else if let settings = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(settings)
        }
    }

    private func useSound() {
        let s = AVAudioSession.sharedInstance()
        // A2DP keeps Bluetooth headphones in good quality by using the phone's own microphone.
        try? s.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker, .allowBluetoothA2DP])
        try? s.setPreferredSampleRate(48000)
        try? s.setPreferredIOBufferDuration(128.0 / 48000)
        try? s.setActive(true)
        tellRoute()
    }

    private func tellRoute() {
        let out = AVAudioSession.sharedInstance().currentRoute.outputs.map(\.portType)
        let now = out.contains(.builtInSpeaker) || out.contains(.builtInReceiver)
        let bluetooth = out.contains { [.bluetoothA2DP, .bluetoothLE, .bluetoothHFP].contains($0) }
        let changed = speakers != nil && speakers != now
        speakers = now
        Core.ask("route", ["speakers": now, "bluetooth": bluetooth, "changed": changed])
    }
}
