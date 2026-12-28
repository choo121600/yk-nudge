// yk-nudge-overlay: click-through, non-activating screen overlay shown while a
// security key waits for a touch.
// Usage: yk-nudge-overlay HEADLINE [DETAIL [TITLE [SECONDS]]]
// Exits on SIGTERM, when its parent (the sk-helper wrapper) goes away, or
// after a safety timeout. With SECONDS it outlives its parent and exits after
// that time instead.

import AppKit

let arguments = CommandLine.arguments
let headline = arguments.count > 1 ? arguments[1] : "Security key request"
let detail = arguments.count > 2 ? arguments[2] : ""
let titleText = arguments.count > 3 ? arguments[3] : "Touch your security key"
let fixedDuration = arguments.count > 4 ? TimeInterval(arguments[4]) : nil
let parentPID = getppid()
let timeout: TimeInterval = fixedDuration ?? 90

func label(_ text: String, font: NSFont, color: NSColor) -> NSTextField {
    let field = NSTextField(labelWithString: text)
    field.font = font
    field.textColor = color
    field.lineBreakMode = .byTruncatingMiddle
    field.maximumNumberOfLines = 1
    field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    return field
}

func makeCard() -> NSView {
    let card = NSVisualEffectView()
    card.material = .hudWindow
    card.state = .active
    card.blendingMode = .behindWindow
    card.appearance = NSAppearance(named: .darkAqua)
    card.wantsLayer = true
    card.layer?.cornerRadius = 16
    card.layer?.masksToBounds = true
    card.layer?.borderWidth = 1
    card.layer?.borderColor = NSColor.systemRed.withAlphaComponent(0.6).cgColor

    let icon = NSImageView()
    let config = NSImage.SymbolConfiguration(pointSize: 28, weight: .semibold)
    icon.image = NSImage(systemSymbolName: "key.fill", accessibilityDescription: "Security key")?
        .withSymbolConfiguration(config)
    icon.contentTintColor = .systemRed

    let title = label(titleText, font: .systemFont(ofSize: 20, weight: .semibold), color: .white)
    let command = label(headline, font: .monospacedSystemFont(ofSize: 14, weight: .medium), color: .white)
    // Long commands wrap, so an approval shows all of what it approves.
    command.maximumNumberOfLines = 0
    command.lineBreakMode = .byCharWrapping
    command.preferredMaxLayoutWidth = 640
    var rows: [NSView] = [title, command]
    if !detail.isEmpty, detail != headline {
        rows.append(label(detail, font: .monospacedSystemFont(ofSize: 12, weight: .regular), color: .secondaryLabelColor))
    }
    let text = NSStackView(views: rows)
    text.orientation = .vertical
    text.alignment = .leading
    text.spacing = 4
    text.setClippingResistancePriority(.required, for: .vertical)

    let row = NSStackView(views: [icon, text])
    row.orientation = .horizontal
    row.alignment = .centerY
    row.spacing = 16
    row.setClippingResistancePriority(.required, for: .vertical)
    row.translatesAutoresizingMaskIntoConstraints = false
    card.addSubview(row)
    NSLayoutConstraint.activate([
        row.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 22),
        row.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -26),
        row.topAnchor.constraint(equalTo: card.topAnchor, constant: 18),
        row.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -18),
    ])
    return card
}

func makeWindow(for screen: NSScreen, reduceMotion: Bool) -> NSWindow {
    let window = NSPanel(contentRect: screen.frame, styleMask: [.borderless, .nonactivatingPanel],
                         backing: .buffered, defer: false)
    window.setFrame(screen.frame, display: false)
    window.level = .screenSaver
    window.isOpaque = false
    window.backgroundColor = .clear
    window.hasShadow = false
    window.ignoresMouseEvents = true
    window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]

    let root = NSView(frame: NSRect(origin: .zero, size: screen.frame.size))
    root.wantsLayer = true

    let border = CALayer()
    border.frame = root.bounds
    border.borderWidth = 10
    border.borderColor = NSColor.systemRed.cgColor
    root.layer?.addSublayer(border)
    if !reduceMotion {
        let pulse = CABasicAnimation(keyPath: "opacity")
        pulse.fromValue = 1.0
        pulse.toValue = 0.35
        pulse.duration = 0.45
        pulse.autoreverses = true
        pulse.repeatCount = .infinity
        border.add(pulse, forKey: "pulse")
    }

    let card = makeCard()
    card.translatesAutoresizingMaskIntoConstraints = false
    root.addSubview(card)
    NSLayoutConstraint.activate([
        card.centerXAnchor.constraint(equalTo: root.centerXAnchor),
        card.topAnchor.constraint(equalTo: root.topAnchor, constant: screen.frame.height * 0.18),
        card.widthAnchor.constraint(lessThanOrEqualToConstant: min(760, screen.frame.width - 80)),
        card.widthAnchor.constraint(greaterThanOrEqualToConstant: 360),
    ])

    window.contentView = root
    return window
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)

let reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
let windows = NSScreen.screens.map { makeWindow(for: $0, reduceMotion: reduceMotion) }
windows.forEach { $0.orderFrontRegardless() }

let started = Date()
Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { _ in
    let orphaned = fixedDuration == nil && getppid() != parentPID
    if orphaned || Date().timeIntervalSince(started) > timeout {
        exit(0)
    }
}

app.run()
