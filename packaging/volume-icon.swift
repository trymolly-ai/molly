import AppKit

// Render the volume separately from Molly.app, using the same vector mark.
let mark = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
let target = URL(fileURLWithPath: CommandLine.arguments[2])
try FileManager.default.createDirectory(at: target, withIntermediateDirectories: true)
let path = try XMLDocument(xmlString: mark).nodes(forXPath: "//*[local-name()='path']/@d").first!.stringValue!

for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = size * scale
        // Give the inset a little more contrast at Finder's smallest sizes.
        let edge = max(2.0, 220.0 / Double(pixels))
        let metal = size <= 32 ? "#aaa" : "#bbb"
        let svg = """
        <svg xmlns="http://www.w3.org/2000/svg" width="\(pixels)" height="\(pixels)" viewBox="0 0 512 512">
          <defs>
            <linearGradient id="case">
              <stop stop-color="#dedede"/><stop offset=".014" stop-color="#bcbcbc"/>
              <stop offset=".035" stop-color="#f4f4f4"/><stop offset=".09" stop-color="#ddd"/>
              <stop offset=".9" stop-color="#ddd"/><stop offset=".965" stop-color="#fafafa"/>
              <stop offset=".987" stop-color="#bbb"/><stop offset="1" stop-color="#ddd"/>
            </linearGradient>
            <radialGradient id="light" cy=".19" r=".91">
              <stop stop-color="#fff" stop-opacity=".68"/><stop offset="1" stop-color="#fff" stop-opacity="0"/>
            </radialGradient>
            <linearGradient id="front" x2="0" y2="1">
              <stop stop-color="#d3d3d3"/><stop offset="1" stop-color="#aaa"/>
            </linearGradient>
            <linearGradient id="inset" x2="0" y2="1">
              <stop stop-color="\(metal)"/><stop offset="1" stop-color="#aaa"/>
            </linearGradient>
            <path id="m" d="\(path)"/>
          </defs>
          <rect x="76" y="37" width="360" height="437" rx="34" ry="27" fill="url(#case)" stroke="#000" stroke-opacity=".09"/>
          <rect x="76" y="37" width="360" height="437" rx="34" ry="27" fill="url(#light)"/>
          <path d="M96 41 Q102 38 114 38 H398 Q410 38 416 41" fill="none" stroke="#fff" stroke-opacity=".7"/>
          <rect x="76" y="421" width="360" height="54" rx="34" ry="27" fill="#666"/>
          <rect x="77" y="423" width="358" height="52" rx="33" ry="26" fill="url(#front)" stroke="#fff" stroke-opacity=".85"/>
          <ellipse cx="396" cy="450" rx="10" ry="7.5" fill="#fff" stroke="#aaa"/>
          <g transform="translate(144 169)" xmlns:xlink="http://www.w3.org/1999/xlink">
            <use xlink:href="#m" transform="translate(-1 \(edge)) scale(.361)" fill="#fff"/>
            <use xlink:href="#m" transform="scale(.361)" fill="#8f8f8f"/>
            <use xlink:href="#m" transform="translate(-0.8 \(edge)) scale(.361 \((109.0-edge)/302.063))" fill="url(#inset)"/>
          </g>
        </svg>
        """
        let image = NSImage(data: Data(svg.utf8))!
        let bitmap = NSBitmapImageRep(data: image.tiffRepresentation!)!
        let name = "icon_\(size)x\(size)\(scale == 2 ? "@2x" : "").png"
        try bitmap.representation(using: .png, properties: [:])!.write(to: target.appendingPathComponent(name))
    }
}
