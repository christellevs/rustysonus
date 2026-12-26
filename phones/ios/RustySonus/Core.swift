import Foundation

struct Friend: Decodable, Identifiable, Equatable {
    var id: String
    var name: String
    var connected: Bool
    var delayMs: Double
    var health: String
    var trouble: Bool
    var level: Double
    var volume: Double
    var muted: Bool
}

struct Beat: Decodable, Equatable {
    var on: Bool
    var ready: Bool
    var bpm: Int
    var beats: Int
}

struct Message: Decodable, Equatable {
    var from: String
    var text: String
    var mine: Bool
}

struct Room: Decodable, Equatable {
    var title: String
    var invite: String
    var connected: Bool
    var muted: Bool
    var listening: Bool
    var level: Double
    var automatic: Bool
    var adjusted: [String]
    var notes: [String]
    var beat: Beat
    var friends: [Friend]
    var chat: [Message]
}

struct Check: Decodable, Equatable {
    var say: String
    var level: Double
    var done: Bool
    var silent: Bool
    var speakers: Bool
}

struct Snapshot: Decodable, Equatable {
    var name = ""
    var error: String?
    var offered: String?
    var recent: [String] = []
    var check: Check?
    var room: Room?
}

/// The Rust side: rooms, sound and settings.
enum Core {
    /// Joining may look up a server, so nothing here runs on the thread that draws.
    private static let queue = DispatchQueue(label: "core", qos: .userInitiated)

    static func open() {
        let folder = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].path
        queue.async { rustysonus_open(folder) }
    }

    static func ask(_ what: String, _ with: [String: Any] = [:]) {
        var all = with
        all["do"] = what
        guard let data = try? JSONSerialization.data(withJSONObject: all), let json = String(data: data, encoding: .utf8) else { return }
        queue.async { rustysonus_ask(json) }
    }

    static func read() async -> Snapshot? {
        await withCheckedContinuation { done in
            queue.async {
                guard let text = rustysonus_view() else { return done.resume(returning: nil) }
                defer { rustysonus_free(text) }
                let decoder = JSONDecoder()
                decoder.keyDecodingStrategy = .convertFromSnakeCase
                done.resume(returning: try? decoder.decode(Snapshot.self, from: Data(String(cString: text).utf8)))
            }
        }
    }
}
