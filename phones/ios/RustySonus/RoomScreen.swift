import SwiftUI

struct RoomScreen: View {
    var room: Room
    var offered: String?
    @EnvironmentObject private var model: Model
    @State private var chatting = false
    @State private var leaving = false
    @State private var seen = 0

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text(room.title).font(.title2.weight(.semibold)).lineLimit(1).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Leave") { leaving = true }.buttonStyle(PlainButton())
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            ScrollView {
                VStack(alignment: .leading, spacing: 12) { cards }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 8)
            }
            HStack(spacing: 10) {
                Button(room.muted ? "Unmute" : "Mute") { Core.ask("mute", ["on": !room.muted]) }.buttonStyle(PlainButton(on: room.muted, wide: true))
                invite.buttonStyle(PlainButton(wide: true))
                Button(unread > 0 ? "Chat (\(unread))" : "Chat") { chatting = true }.buttonStyle(PlainButton(wide: true))
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(Color.tinted.ignoresSafeArea(edges: .bottom))
        }
        .sheet(isPresented: $chatting) { ChatSheet(chat: room.chat).presentationDetents([.medium, .large]) }
        .onChange(of: chatting ? room.chat.count : 0) { _, n in seen = max(seen, n) }
        .confirmationDialog("You can come back with the same invite.", isPresented: $leaving, titleVisibility: .visible) {
            Button("Leave the room", role: .destructive) { model.leave() }
        }
    }

    private var unread: Int { room.chat.count - seen }

    private var invite: some View {
        ShareLink("Invite", item: "Come play music with me in RustySonus. Open the app and paste this:\n\(room.invite)").labelStyle(.titleOnly)
    }

    @ViewBuilder private var cards: some View {
        if let offered {
            Card {
                Text("You are invited to \(offered).")
                HStack(spacing: 12) {
                    Button("Switch room") { model.enter("join") }.buttonStyle(PlainButton(wide: true))
                    Button("Not now") { Core.ask("dismiss") }.buttonStyle(PlainButton(wide: true))
                }
            }
        }
        if room.friends.isEmpty {
            Card {
                Text("Send your friends an invite").font(.title3.weight(.semibold))
                Text(room.connected ? "Friends can join from any network." : "Connecting to the meeting server…").foregroundStyle(.soft)
                invite.buttonStyle(MainButton()).disabled(!room.connected)
            }
        }
        if room.listening {
            Card(color: .peach) {
                Text("You are only listening. Friends cannot hear you.")
                Button("Allow the microphone") { model.allowMicrophone() }.buttonStyle(PlainButton())
            }
        }
        if !room.notes.isEmpty {
            Card(color: .peach) { ForEach(room.notes, id: \.self) { Text($0) } }
        }
        Card {
            HStack {
                Text("You").font(.headline)
                Spacer()
                if room.muted { Text("Muted").foregroundStyle(.hot) }
            }
            Meter(level: room.level)
        }
        ForEach(room.friends) { FriendCard(friend: $0) }
        BeatCard(beat: room.beat)
        if !room.adjusted.isEmpty {
            Text("Adjusted for you: \(room.adjusted.joined(separator: ", ")).").font(.footnote).foregroundStyle(.soft)
        }
        if !room.automatic {
            Button("Balance volumes for me") { Core.ask("automatic") }.buttonStyle(PlainButton())
        }
    }
}

private struct BeatCard: View {
    var beat: Beat
    @State private var dragged: Double?

    var body: some View {
        Card {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Metronome").font(.headline)
                    Text(beat.ready ? "Anyone can change it" : "Needs someone with a microphone").font(.footnote).foregroundStyle(.soft)
                }
                Spacer()
                Button(beat.on ? "Stop" : "Start") { Core.ask("beat", ["on": !beat.on]) }
                    .buttonStyle(PlainButton(on: beat.on))
                    .disabled(!beat.ready)
                    .accessibilityLabel(beat.on ? "Stop metronome" : "Start metronome")
            }
            stepper("\(beat.bpm) bpm", "tempo") { Core.ask("beat", ["bpm": beat.bpm + $0]) }
            Slider(value: tempo, in: 30...300) { editing in if !editing { dragged = nil } }.accessibilityLabel("Tempo")
            stepper(beat.beats == 1 ? "1 beat" : "\(beat.beats) beats", "beats in a bar") { step in
                if beat.beats + step > 0 { Core.ask("beat", ["beats": beat.beats + step]) }
            }
        }
    }

    private func stepper(_ text: String, _ what: String, step: @escaping (Int) -> Void) -> some View {
        HStack {
            Button("−") { step(-1) }.buttonStyle(PlainButton()).accessibilityLabel("Less \(what)")
            Text(text).font(.title3).monospacedDigit().frame(maxWidth: .infinity)
            Button("+") { step(1) }.buttonStyle(PlainButton()).accessibilityLabel("More \(what)")
        }
    }

    private var tempo: Binding<Double> {
        Binding {
            dragged ?? Double(beat.bpm)
        } set: {
            dragged = $0
            Core.ask("beat", ["bpm": Int($0.rounded())])
        }
    }
}

private struct FriendCard: View {
    var friend: Friend
    @State private var dragged: Double?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(friend.name).font(.headline).lineLimit(1)
                Spacer()
                if friend.connected {
                    Text("\(Int(friend.delayMs)) ms").font(.title3.weight(.semibold)).monospacedDigit().foregroundStyle(friend.delayMs > 60 ? .hot : .ink)
                }
            }
            if friend.connected {
                Text(friend.health).font(.footnote).foregroundStyle(friend.trouble ? .hot : .soft)
                Meter(level: friend.level)
                HStack(spacing: 12) {
                    Slider(value: volume, in: 0...2) { editing in if !editing { dragged = nil } }.accessibilityLabel("Volume of \(friend.name)")
                    Button(friend.muted ? "Muted" : "Mute") { Core.ask("friend", ["id": friend.id, "muted": !friend.muted]) }.buttonStyle(PlainButton(on: friend.muted))
                        .accessibilityLabel(friend.muted ? "Unmute \(friend.name)" : "Mute \(friend.name)")
                }
            }
        }
        .padding(16)
        .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(.line) }
    }

    private var volume: Binding<Double> {
        Binding {
            dragged ?? friend.volume
        } set: {
            dragged = $0
            Core.ask("friend", ["id": friend.id, "volume": $0])
        }
    }
}

private struct ChatSheet: View {
    var chat: [Message]
    @State private var draft = ""

    var body: some View {
        VStack(spacing: 12) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if chat.isEmpty { Text("No messages yet.").foregroundStyle(.soft) }
                    ForEach(Array(chat.enumerated()), id: \.offset) { _, m in
                        VStack(alignment: .leading) {
                            Text(m.mine ? "You" : m.from).font(.footnote).foregroundStyle(.soft)
                            Text(m.text)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .defaultScrollAnchor(.bottom)
            HStack(alignment: .bottom, spacing: 10) {
                Field(label: "Message everyone", hint: "", text: $draft).submitLabel(.send).onSubmit(send)
                Button("Send", action: send).buttonStyle(PlainButton())
            }
        }
        .padding(20)
        .foregroundStyle(Color.ink)
    }

    private func send() {
        if !draft.isEmpty { Core.ask("say", ["text": draft]) }
        draft = ""
    }
}
