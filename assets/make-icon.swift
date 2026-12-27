// Draws the app icon: swift assets/make-icon.swift <output.iconset>
import AppKit
let out = URL(fileURLWithPath: CommandLine.arguments[1])
try! FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
func draw(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let t = NSAffineTransform(); t.scale(by: CGFloat(px) / 1024); t.concat()
    let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 186, yRadius: 186)
    NSGradient(starting: NSColor(srgbRed: 0.08, green: 0.62, blue: 0.56, alpha: 1),
               ending: NSColor(srgbRed: 0.04, green: 0.36, blue: 0.36, alpha: 1))!.draw(in: tile, angle: -90)
    NSColor.white.set()
    func arrow(_ y: CGFloat, _ dir: CGFloat) {
        let p = NSBezierPath(); p.lineWidth = 74; p.lineCapStyle = .round; p.lineJoinStyle = .round
        let x = { (v: CGFloat) in 512 + dir * v }
        p.move(to: NSPoint(x: x(-210), y: y)); p.line(to: NSPoint(x: x(210), y: y))
        p.move(to: NSPoint(x: x(95), y: y + 115)); p.line(to: NSPoint(x: x(210), y: y)); p.line(to: NSPoint(x: x(95), y: y - 115))
        p.stroke()
    }
    arrow(637, 1); arrow(387, -1)
    return rep.representation(using: .png, properties: [:])!
}
for s in [16, 32, 128, 256, 512] {
    try! draw(s).write(to: out.appendingPathComponent("icon_\(s)x\(s).png"))
    try! draw(s * 2).write(to: out.appendingPathComponent("icon_\(s)x\(s)@2x.png"))
}
