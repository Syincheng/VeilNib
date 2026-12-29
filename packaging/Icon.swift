// Original, resolution-independent app icon. The application itself is pure Rust.
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let output = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let space = CGColorSpace(name: CGColorSpace.sRGB)!

func color(_ value: Int, _ opacity: CGFloat = 1) -> CGColor {
  let channels = [16, 8, 0].map { CGFloat((value >> $0) & 255) / 255.0 }
  return CGColor(colorSpace: space, components: channels + [opacity])!
}

func draw(size: Int, scale: Int) {
  let pixels = size * scale
  let ctx = CGContext(
    data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0, space: space,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  let k = CGFloat(pixels) / 1024
  ctx.translateBy(x: 0, y: CGFloat(pixels))
  ctx.scaleBy(x: k, y: -k)
  ctx.setAllowsAntialiasing(true)
  ctx.setLineJoin(.round)
  ctx.setLineCap(.round)
  func rounded(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: CGFloat, _ ink: Int) {
    let shape = CGPath(
      roundedRect: CGRect(x: x, y: y, width: w, height: h), cornerWidth: r, cornerHeight: r,
      transform: nil)
    ctx.addPath(shape)
    ctx.setFillColor(color(ink))
    ctx.fillPath()
  }
  func shadow(_ dy: CGFloat, _ blur: CGFloat) {
    ctx.setShadow(
      offset: CGSize(width: 0, height: -dy * k), blur: blur * k, color: color(0x0b2d2a, 0.23))
  }
  ctx.saveGState()
  shadow(14, 25)
  rounded(100, 100, 824, 824, 185, 0x226d63)
  ctx.restoreGState()
  rounded(106, 106, 812, 803, 179, 0x287b6e)

  ctx.saveGState()
  shadow(17, 29)
  rounded(268, 208, 445, 592, 67, 0xf5faf8)
  ctx.restoreGState()
  rounded(336, 303, 158, 32, 16, 0x70a89d)
  rounded(336, 387, 307, 57, 16, 0x1b3d3c)
  rounded(336, 481, 202, 57, 16, 0x1b3d3c)
  if pixels > 24 {
    rounded(336, 586, 125, 30, 15, 0x9ec7bd)
    rounded(336, 657, 84, 30, 15, 0x9ec7bd)
  }

  let shield = CGMutablePath()
  shield.move(to: CGPoint(x: 667, y: 480))
  shield.addCurve(
    to: CGPoint(x: 504, y: 535), control1: CGPoint(x: 615, y: 514),
    control2: CGPoint(x: 569, y: 525))
  shield.addLine(to: CGPoint(x: 504, y: 638))
  shield.addCurve(
    to: CGPoint(x: 667, y: 835), control1: CGPoint(x: 504, y: 735),
    control2: CGPoint(x: 578, y: 791))
  shield.addCurve(
    to: CGPoint(x: 830, y: 638), control1: CGPoint(x: 756, y: 791),
    control2: CGPoint(x: 830, y: 735))
  shield.addLine(to: CGPoint(x: 830, y: 535))
  shield.addCurve(
    to: CGPoint(x: 667, y: 480), control1: CGPoint(x: 765, y: 525),
    control2: CGPoint(x: 719, y: 514))
  shield.closeSubpath()
  ctx.saveGState()
  shadow(14, 21)
  ctx.addPath(shield)
  ctx.setFillColor(color(0xa8ead5))
  ctx.setLineWidth(16)
  ctx.setStrokeColor(color(0xe1fff4))
  ctx.drawPath(using: .fillStroke)
  ctx.restoreGState()
  ctx.move(to: CGPoint(x: 588, y: 645))
  ctx.addLine(to: CGPoint(x: 644, y: 702))
  ctx.addLine(to: CGPoint(x: 747, y: 594))
  ctx.setLineWidth(44)
  ctx.setStrokeColor(color(0x175f54))
  ctx.strokePath()

  let name = "icon_\(size)x\(size)" + (scale == 1 ? "" : "@2x") + ".png"
  let dest = CGImageDestinationCreateWithURL(
    output.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString, 1, nil)!
  CGImageDestinationAddImage(dest, ctx.makeImage()!, nil)
  precondition(CGImageDestinationFinalize(dest))
}
for size in [16, 32, 128, 256, 512] {
  for scale in 1...2 { draw(size: size, scale: scale) }
}
