#!/usr/bin/env swift
// Renders Workstation brand app icons (AppIcon.icns + AppIcon.png) with CoreGraphics.
// Usage: swift apps/desktop/scripts/render-brand-icons.swift [out_dir]
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let scriptURL = URL(fileURLWithPath: #filePath)
let defaultAssets = scriptURL.deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("assets")
let outDir = CommandLine.arguments.count > 1
    ? URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
    : defaultAssets

try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)

func rgb(_ hex: UInt32, _ alpha: CGFloat = 1.0) -> CGColor {
    CGColor(
        srgbRed: CGFloat((hex >> 16) & 0xFF) / 255.0,
        green: CGFloat((hex >> 8) & 0xFF) / 255.0,
        blue: CGFloat(hex & 0xFF) / 255.0,
        alpha: alpha
    )
}

let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!

func squirclePath(_ rect: CGRect) -> CGPath {
    CGPath(roundedRect: rect, cornerWidth: 192, cornerHeight: 192, transform: nil)
}

func drawIcon(pixels: Int) -> CGImage {
    let ctx = CGContext(
        data: nil,
        width: pixels,
        height: pixels,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    let s = CGFloat(pixels) / 1024.0
    ctx.scaleBy(x: s, y: s)

    // macOS HIG 1024 grid: 824x824 centered squircle.
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    let outer = squirclePath(tile)

    // Soft ambient drop shadow (omitted on tiny sizes for crispness).
    if pixels >= 128 {
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 28, color: rgb(0x000000, 0.5))
        ctx.addPath(outer)
        ctx.setFillColor(rgb(0x1A1713))
        ctx.fillPath()
        ctx.restoreGState()
    }

    ctx.saveGState()
    ctx.addPath(outer)
    ctx.clip()

    // Base warm graphite diagonal gradient (top-left brighter, bottom-right deeper).
    let bgGrad = CGGradient(colorsSpace: colorSpace, colors: [rgb(0x322C24), rgb(0x1E1A15), rgb(0x13110E)] as CFArray, locations: [0.0, 0.55, 1.0])!
    ctx.drawLinearGradient(bgGrad, start: CGPoint(x: 200, y: 880), end: CGPoint(x: 840, y: 150), options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])

    // Warm radial forge glow behind mark.
    let glow = CGGradient(colorsSpace: colorSpace, colors: [rgb(0xF0A843, 0.20), rgb(0xF0A843, 0.0)] as CFArray, locations: [0.0, 1.0])!
    ctx.drawRadialGradient(glow, startCenter: CGPoint(x: 520, y: 490), startRadius: 0, endCenter: CGPoint(x: 520, y: 490), endRadius: 430, options: [])

    // Inner rim highlight (same path, half clipped = 2.25pt crisp inner rim).
    ctx.addPath(outer)
    ctx.setLineWidth(4.5)
    ctx.setStrokeColor(rgb(0xFFE2AE, 0.14))
    ctx.strokePath()

    // Brand mark (128-unit top-left grid converted to CG bottom-left coordinates).
    let markScale: CGFloat = pixels <= 32 ? 6.05 : 5.75
    let boost: CGFloat = pixels <= 32 ? 1.24 : (pixels <= 64 ? 1.10 : 1.0)
    let originX: CGFloat = 512.0 - 64.0 * markScale
    let originYTop: CGFloat = 512.0 - 62.0 * markScale - (pixels <= 32 ? -4.0 : 8.0)
    func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
        CGPoint(x: originX + x * markScale, y: 1024.0 - (originYTop + y * markScale))
    }

    func solidStroke(_ pts: [(CGFloat, CGFloat)], width: CGFloat, color: CGColor) {
        let p = CGMutablePath()
        p.move(to: pt(pts[0].0, pts[0].1))
        for i in 1..<pts.count { p.addLine(to: pt(pts[i].0, pts[i].1)) }
        ctx.saveGState()
        if pixels >= 128 {
            ctx.setShadow(offset: CGSize(width: 0, height: -8), blur: 18, color: rgb(0x000000, 0.45))
        }
        ctx.addPath(p)
        ctx.setLineWidth(width * markScale)
        ctx.setLineCap(.round)
        ctx.setLineJoin(.round)
        ctx.setStrokeColor(color)
        ctx.strokePath()
        ctx.restoreGState()
    }

    // Stone warp leg drawn first; amber weft ribbon drawn second covers the junction cap cleanly.
    solidStroke([(26, 42), (45, 90)], width: 14.0 * boost, color: rgb(0xA99B85))
    solidStroke([(45, 90), (64, 34), (83, 90), (102, 42)], width: 14.0 * boost, color: rgb(0xF2A33B))

    ctx.restoreGState() // outer clip
    return ctx.makeImage()!
}

func writePNG(_ cg: CGImage, to url: URL) throws {
    let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, cg, nil)
    guard CGImageDestinationFinalize(dest) else {
        throw NSError(domain: "icon-write", code: 1)
    }
}

let fm = FileManager.default
let iconsetURL = fm.temporaryDirectory.appendingPathComponent("Workstation-\(ProcessInfo.processInfo.processIdentifier).iconset", isDirectory: true)
try? fm.removeItem(at: iconsetURL)
try fm.createDirectory(at: iconsetURL, withIntermediateDirectories: true)

let entries: [(String, Int)] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

for (name, px) in entries {
    try writePNG(drawIcon(pixels: px), to: iconsetURL.appendingPathComponent(name))
}

let icnsURL = outDir.appendingPathComponent("AppIcon.icns")
try? fm.removeItem(at: icnsURL)
let proc = Process()
proc.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
proc.arguments = ["-c", "icns", iconsetURL.path, "-o", icnsURL.path]
try proc.run()
proc.waitUntilExit()
guard proc.terminationStatus == 0 else {
    fputs("iconutil failed with \(proc.terminationStatus)\n", stderr)
    exit(1)
}

try writePNG(drawIcon(pixels: 1024), to: outDir.appendingPathComponent("AppIcon.png"))
try writePNG(drawIcon(pixels: 512), to: outDir.appendingPathComponent("AppIcon-512.png"))
try? fm.removeItem(at: iconsetURL)

print("Rendered AppIcon.icns, AppIcon.png (1024), AppIcon-512.png into \(outDir.path)")
