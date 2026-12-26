import SwiftUI

extension Color {
    init(hex: UInt32) {
        self.init(red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255)
    }
}

extension ShapeStyle where Self == Color {
    static var ink: Color { Color(hex: 0x2B2540) }
    static var soft: Color { Color(hex: 0x625B78) }
    static var line: Color { Color(hex: 0xD6CFE6) }
    static var tinted: Color { Color(hex: 0xF6F3FD) }
    static var press: Color { Color(hex: 0xECE5FA) }
    static var lilac: Color { Color(hex: 0xCDB6F0) }
    static var peach: Color { Color(hex: 0xFDEEE6) }
    static var hot: Color { Color(hex: 0xBD3F22) }
}

/// The one thing to press on a screen.
struct MainButton: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(maxWidth: .infinity, minHeight: 54)
            .background(.ink.opacity(enabled ? (configuration.isPressed ? 0.8 : 1) : 0.35), in: .rect(cornerRadius: 14))
            .foregroundStyle(.white)
    }
}

struct PlainButton: ButtonStyle {
    var on = false
    var wide = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .lineLimit(1)
            .padding(.horizontal, 14)
            .frame(maxWidth: wide ? .infinity : nil, minHeight: 48)
            .background(on ? .peach : configuration.isPressed ? .press : .white, in: .rect(cornerRadius: 12))
            .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(on ? .hot : .line, lineWidth: on ? 1.5 : 1) }
            .foregroundStyle(on ? .hot : .ink)
            .opacity(enabled ? 1 : 0.5)
            .contentShape(.rect)
    }
}

struct Card<Content: View>: View {
    var color: Color = .tinted
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .background(color, in: .rect(cornerRadius: 16))
    }
}

struct Meter: View {
    var level: Double

    var body: some View {
        let part = min(max((20 * log10(max(level, 1e-5)) + 60) / 60, 0), 1)
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Color.press
                (level > 0.9 ? Color.hot : .lilac).frame(width: g.size.width * part)
            }
        }
        .frame(height: 10)
        .clipShape(.capsule)
    }
}

struct Field: View {
    var label: String
    var hint: String
    @Binding var text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label)
            TextField(hint, text: $text)
                .padding(.horizontal, 14)
                .frame(minHeight: 50)
                .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(.line) }
                .accessibilityLabel(label)
        }
    }
}
