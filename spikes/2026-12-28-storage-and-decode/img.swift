import Foundation
import CoreGraphics
import ImageIO
import CoreImage
import UniformTypeIdentifiers
func now() -> Double { Double(DispatchTime.now().uptimeNanoseconds)/1e6 }
let a = CommandLine.arguments
let fm = FileManager.default
func files(_ d: String, _ ext: String, _ pre: String) -> [URL] {
  ((try? fm.contentsOfDirectory(at: URL(fileURLWithPath: d), includingPropertiesForKeys: nil)) ?? [])
    .filter { $0.pathExtension == ext && $0.lastPathComponent.hasPrefix(pre) }.sorted { $0.path < $1.path }
}
func thumb(_ u: URL, _ px: Int) -> CGImage? {
  guard let s = CGImageSourceCreateWithURL(u as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary) else { return nil }
  return CGImageSourceCreateThumbnailAtIndex(s, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true,
    kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: px,
    kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
}
func write(_ i: CGImage, _ u: URL, _ type: String, _ q: Double) -> Bool {
  guard let d = CGImageDestinationCreateWithURL(u as CFURL, type as CFString, 1, nil) else { return false }
  CGImageDestinationAddImage(d, i, [kCGImageDestinationLossyCompressionQuality: q] as CFDictionary)
  return CGImageDestinationFinalize(d)
}
if a[1] == "gen" {
  let out = URL(fileURLWithPath: a[3]); let ctx = CIContext()
  let srcs = (fm.enumerator(at: URL(fileURLWithPath: a[2]), includingPropertiesForKeys: nil)!.allObjects as! [URL]).filter { $0.pathExtension == "jpg" }.sorted { $0.path < $1.path }
  let p3 = CGColorSpace(name: CGColorSpace.displayP3)!
  for (n, s) in srcs.prefix(6).enumerated() {
    for (tag, w, h) in [("12", 4032.0, 3024.0), ("24", 6000.0, 4000.0)] {
      guard let im = CIImage(contentsOf: s) else { continue }
      let k = max(w/im.extent.width, h/im.extent.height)
      let r = CGRect(x: 0, y: 0, width: w, height: h)
      let up = im.applyingFilter("CILanczosScaleTransform", parameters: ["inputScale": k]).cropped(to: r)
      let noise = CIFilter(name: "CIRandomGenerator")!.outputImage!.applyingFilter("CIColorMatrix", parameters: [
        "inputRVector": CIVector(x: 0.14, y: 0, z: 0, w: 0), "inputGVector": CIVector(x: 0, y: 0.14, z: 0, w: 0),
        "inputBVector": CIVector(x: 0, y: 0, z: 0.14, w: 0), "inputAVector": CIVector(x: 0, y: 0, z: 0, w: 0)]).cropped(to: r)
      let f = noise.applyingFilter("CIAdditionCompositing", parameters: ["inputBackgroundImage": up]).cropped(to: r)
      let q = [CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String): 0.93]
      try? ctx.writeJPEGRepresentation(of: f, to: out.appendingPathComponent("\(tag)_\(n).jpg"), colorSpace: p3, options: q)
      if tag == "12" { try? ctx.writeHEIFRepresentation(of: f, to: out.appendingPathComponent("\(tag)_\(n).heic"), format: .RGBA8, colorSpace: p3, options: [CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String): 0.85]) }
    }
  }
  let types = CGImageDestinationCopyTypeIdentifiers() as! [String]
  print("ImageIO can write:", types.filter { $0.contains("astc") || $0.contains("ktx") || $0.contains("heic") || $0.contains("avif") || $0.contains("jxl") || $0.contains("jpeg") })
} else {
  let d = a[2]; let cores = ProcessInfo.processInfo.activeProcessorCount
  print("cores \(cores)")
  for (pre, ext) in [("12_", "jpg"), ("12_", "heic"), ("24_", "jpg")] {
    let fs = files(d, ext, pre); if fs.isEmpty { print("none", pre, ext); continue }
    let mb = fs.map { (try! fm.attributesOfItem(atPath: $0.path)[.size] as! Double)/1e6 }.reduce(0,+)/Double(fs.count)
    _ = thumb(fs[0], 512)
    var lat: [Double] = []; for i in 0..<12 { let t = now(); _ = thumb(fs[i % fs.count], 512); lat.append(now()-t) }
    lat.sort()
    var rates: [Double] = []
    for _ in 0..<3 { let n = 360; let t = now(); DispatchQueue.concurrentPerform(iterations: n) { i in autoreleasepool { _ = thumb(fs[i % fs.count], 512) } }; rates.append(Double(n)/((now()-t)/1000)) }
    var full: [Double] = []; for i in 0..<8 { let t = now(); autoreleasepool { let s = CGImageSourceCreateWithURL(fs[i % fs.count] as CFURL, nil)!; _ = CGImageSourceCreateImageAtIndex(s, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary) }; full.append(now()-t) }
    full.sort()
    print(String(format: "%@MP %@ avg %.1fMB | 512px thumb: %.1f ms single, %.0f img/s all-core (runs %.0f/%.0f/%.0f) | full decode %.0f ms", String(pre.prefix(2)), ext, mb, lat[6], rates.sorted()[1], rates[0], rates[1], rates[2], full[4]))
  }
  let t512 = files(d, "jpg", "12_").compactMap { thumb($0, 512) }; let t64 = files(d, "jpg", "12_").compactMap { thumb($0, 64) }
  for (type, ext, q) in [("public.jpeg", "jpg", 0.8), ("public.heic", "heic", 0.7), ("org.khronos.ktx", "ktx", 0.8), ("org.khronos.astc", "astc", 0.8)] {
    for (nm, set) in [("512", t512), ("64", t64)] {
      let us = set.indices.map { URL(fileURLWithPath: d).appendingPathComponent("t\(nm)_\($0).\(ext)") }
      let t0 = now(); var ok = true; for r in 0..<5 { for (i, im) in set.enumerated() { _ = r; ok = write(im, us[i], type, q) && ok } }
      if !ok { print("\(type) \(nm)px: not writable"); continue }
      let enc = (now()-t0)/Double(5*set.count)
      let kb = us.map { (try! fm.attributesOfItem(atPath: $0.path)[.size] as! Double)/1e3 }.reduce(0,+)/Double(us.count)
      let n = 4000; let t1 = now()
      DispatchQueue.concurrentPerform(iterations: n) { i in autoreleasepool { let s = CGImageSourceCreateWithURL(us[i % us.count] as CFURL, nil)!; _ = CGImageSourceCreateImageAtIndex(s, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary) } }
      print(String(format: "%@ %@px: %.1f KB, encode %.2f ms, cached-thumb decode %.0f img/s all-core", type, nm, kb, enc, Double(n)/((now()-t1)/1000)))
    }
  }
}
