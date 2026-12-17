#!/usr/bin/env swift
import Foundation
import CoreGraphics
import ImageIO

// Run from the project root. All sizes come from the original square artwork.
let folder = URL(fileURLWithPath: "packaging", isDirectory: true)
// mascot.png draws the in-app header; app-icon.png draws the Finder, Dock and window icon.
func load(_ name: String) -> CGImage {
    let source = CGImageSourceCreateWithURL(folder.appendingPathComponent(name) as CFURL, nil)!
    let image = CGImageSourceCreateImageAtIndex(source, 0, nil)!
    precondition(image.width == image.height)
    return image
}
let mascot = load("mascot.png")
let appIcon = load("app-icon.png")
let iconset = FileManager.default.temporaryDirectory
    .appendingPathComponent(UUID().uuidString).appendingPathExtension("iconset")
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: iconset) }

func exportPNG(_ url: URL, art: CGImage, pixels: Int, inset: Int) {
    let context = CGContext(data: nil, width: pixels, height: pixels, bitsPerComponent: 8,
                            bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let tile = CGRect(x: 0, y: 0, width: pixels, height: pixels)
        .insetBy(dx: CGFloat(inset), dy: CGFloat(inset))
    if inset > 0 {
        let r = tile.width * 0.225
        context.addPath(CGPath(roundedRect: tile, cornerWidth: r, cornerHeight: r, transform: nil))
        context.clip()
    }
    context.interpolationQuality = .high
    context.draw(art, in: tile)
    let dest = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, context.makeImage()!, nil)
    precondition(CGImageDestinationFinalize(dest))
}

// egui rounds the header artwork itself. The window and Dock use a padded tile.
exportPNG(folder.appendingPathComponent("brand.png"), art: mascot, pixels: 128, inset: 0)
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = points * scale
        let suffix = scale == 2 ? "@2x" : ""
        let file = iconset.appendingPathComponent("icon_\(points)x\(points)\(suffix).png")
        let inset = pixels <= 64 ? pixels / 16 : Int((Double(pixels) * 100 / 1024).rounded())
        exportPNG(file, art: appIcon, pixels: pixels, inset: inset)
        if points == 256 && scale == 1 {
            try Data(contentsOf: file).write(to: folder.appendingPathComponent("window.png"), options: .atomic)
        }
    }
}
let tool = Process()
tool.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
tool.arguments = ["-c", "icns", iconset.path, "-o", folder.appendingPathComponent("BooruController.icns").path]
try tool.run()
tool.waitUntilExit()
exit(tool.terminationStatus)
