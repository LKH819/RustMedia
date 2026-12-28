// Draws the Mac's icon, assets/mac/rustmedia.icns: the same as assets/rustmedia.ico, with the margin and the corners that macOS wants.
// Only needed to change it: swift scripts/make-icns.swift
import AppKit

let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
let set = FileManager.default.temporaryDirectory.appendingPathComponent("rustmedia-\(getpid()).iconset")
try FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)

func draw(_ size: Int) -> Data {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let g = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    // Apple's grid: a tile of 824 in 1024.
    let s = CGFloat(size), side = s * 824 / 1024, margin = (s - side) / 2
    let tile = CGRect(x: margin, y: margin, width: side, height: side)
    g.addPath(CGPath(roundedRect: tile, cornerWidth: side * 0.225, cornerHeight: side * 0.225, transform: nil))
    g.clip()
    func color(_ r: CGFloat, _ gr: CGFloat, _ b: CGFloat) -> CGColor { CGColor(srgbRed: r / 255, green: gr / 255, blue: b / 255, alpha: 1) }
    let rust = CGGradient(colorsSpace: space, colors: [color(240, 124, 60), color(178, 62, 24)] as CFArray, locations: [0, 1])!
    g.drawLinearGradient(rust, start: CGPoint(x: 0, y: s - margin), end: CGPoint(x: 0, y: margin), options: [])
    // The triangle's middle of mass is in the middle of the tile. A thick outline makes its corners round.
    let points = [(0.385, 0.29), (0.385, 0.71), (0.745, 0.5)].map { CGPoint(x: margin + side * $0.0, y: margin + side * $0.1) }
    g.addLines(between: points)
    g.closePath()
    g.setFillColor(.white)
    g.setStrokeColor(.white)
    g.setLineJoin(.round)
    g.setLineWidth(side * 0.07)
    g.drawPath(using: .fillStroke)
    return NSBitmapImageRep(cgImage: g.makeImage()!).representation(using: .png, properties: [:])!
}

for points in [16, 32, 128, 256, 512] {
    try draw(points).write(to: set.appendingPathComponent("icon_\(points)x\(points).png"))
    try draw(points * 2).write(to: set.appendingPathComponent("icon_\(points)x\(points)@2x.png"))
}
let made = root.appendingPathComponent("assets/mac/rustmedia.icns")
let tool = try Process.run(URL(fileURLWithPath: "/usr/bin/iconutil"), arguments: ["-c", "icns", set.path, "-o", made.path])
tool.waitUntilExit()
try FileManager.default.removeItem(at: set)
print(tool.terminationStatus == 0 ? "Wrote \(made.path)" : "iconutil failed")
