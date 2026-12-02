// Render a PNG containing black text on white, for Vision OCR fixtures.
//
// Usage: swift scripts/gen-ocr-image.swift <output.png> [token]

import AppKit

guard CommandLine.arguments.count >= 2 else {
    FileHandle.standardError.write(Data("usage: gen-ocr-image.swift <output.png> [token]\n".utf8))
    exit(1)
}

let output = URL(fileURLWithPath: CommandLine.arguments[1])
let token = CommandLine.arguments.count > 2 ? CommandLine.arguments[2] : "zebracorn"
let size = NSSize(width: 1000, height: 220)

let image = NSImage(size: size)
image.lockFocus()
NSColor.white.setFill()
NSBezierPath(rect: NSRect(origin: .zero, size: size)).fill()

let text = "Findside OCR test: \(token) 42" as NSString
let attributes: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 48),
    .foregroundColor: NSColor.black,
]
text.draw(at: NSPoint(x: 40, y: 80), withAttributes: attributes)
image.unlockFocus()

guard
    let tiff = image.tiffRepresentation,
    let bitmap = NSBitmapImageRep(data: tiff),
    let png = bitmap.representation(using: .png, properties: [:])
else {
    FileHandle.standardError.write(Data("could not render PNG\n".utf8))
    exit(1)
}

try png.write(to: output)
print("wrote \(output.path)")
