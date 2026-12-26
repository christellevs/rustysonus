import SwiftUI

struct JoinScreen: View {
    @EnvironmentObject private var model: Model
    @State private var name = ""
    @State private var pasted = ""
    @State private var loaded = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text("Play together").font(.largeTitle.weight(.semibold)).padding(.top, 24).accessibilityAddTraits(.isHeader)
                Text("Plug in wired headphones first, to avoid echo and delay.").foregroundStyle(.soft)
                Field(label: "Your name", hint: "What friends will see", text: $name)
                    .textContentType(.givenName)
                    .submitLabel(.done)
                    .padding(.vertical, 8)
                    .onChange(of: name) { _, now in
                        loaded = true
                        Core.ask("name", ["text": now])
                    }
                soundCheck
                if let offered = model.view.offered {
                    offer(offered)
                } else {
                    startOrPaste
                }
                if let error = model.view.error { Text(error).foregroundStyle(.hot) }
            }
            .frame(maxWidth: 480)
            .padding(24)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .onChange(of: model.view.name, initial: true) { _, saved in if !loaded, !saved.isEmpty { name = saved } }
    }

    @ViewBuilder private var soundCheck: some View {
        if let check = model.view.check {
            Card(color: check.silent ? .peach : .tinted) {
                Text(check.say).font(.title3)
                if !check.done { Meter(level: check.level) }
                if check.done, check.speakers {
                    Text("Plug in headphones before you play with others, or they will hear themselves.").font(.footnote).foregroundStyle(.soft)
                }
                HStack(spacing: 12) {
                    if check.done { Button("Test again") { model.testSound() }.buttonStyle(PlainButton(wide: true)).disabled(model.busy) }
                    Button(check.done ? "Close" : "Stop") { Core.ask("check_over") }.buttonStyle(PlainButton(wide: true))
                }
                if check.silent { Button("Allow the microphone") { model.allowMicrophone() }.buttonStyle(PlainButton(wide: true)) }
            }
        } else {
            Button("Test my microphone and headphones") { model.testSound() }.buttonStyle(PlainButton(wide: true)).disabled(model.busy)
        }
    }

    private func offer(_ title: String) -> some View {
        Card {
            Text("You are invited to").foregroundStyle(.soft)
            Text(title).font(.title2.weight(.semibold))
            Text("They will hear your microphone as soon as you join.").foregroundStyle(.soft)
            HStack(spacing: 12) {
                Button("Join") { model.enter("join") }.buttonStyle(MainButton()).disabled(model.busy)
                Button("Not now") {
                    pasted = ""
                    Core.ask("dismiss")
                }
                .buttonStyle(PlainButton(wide: true))
            }
        }
    }

    @ViewBuilder private var startOrPaste: some View {
        Button(model.busy ? "Starting…" : "Start a room") { model.enter("start") }.buttonStyle(MainButton()).disabled(model.busy)
        Text("You get an invite to send to friends.").foregroundStyle(.soft)
        Field(label: "Got an invite?", hint: "Paste it here", text: $pasted)
            .autocorrectionDisabled()
            .textInputAutocapitalization(.never)
            .padding(.top, 8)
            .onChange(of: pasted) { _, now in
                if now.isEmpty { Core.ask("dismiss") } else { Core.ask("look", ["text": now]) }
            }
        if !model.view.recent.isEmpty {
            Text("Go back to").padding(.top, 8)
            ForEach(Array(model.view.recent.enumerated()), id: \.offset) { i, title in
                Button(title) { model.enter("back", ["index": i]) }.buttonStyle(PlainButton(wide: true)).disabled(model.busy)
            }
        }
    }
}
