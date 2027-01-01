import Foundation
import CoreGraphics
import ImageIO
func now() -> Double { Double(DispatchTime.now().uptimeNanoseconds)/1e6 }
let d = CommandLine.arguments[1]; let fm = FileManager.default
let src = try! fm.contentsOfDirectory(atPath: d).filter { $0.hasPrefix("12_") && $0.hasSuffix(".heic") }.sorted().map { URL(fileURLWithPath: d).appendingPathComponent($0) }
let emb = src.map { u -> URL in
  let o = URL(fileURLWithPath: d).appendingPathComponent("emb_" + u.lastPathComponent)
  let s = CGImageSourceCreateWithURL(u as CFURL, nil)!; let i = CGImageSourceCreateImageAtIndex(s, 0, nil)!
  let w = CGImageDestinationCreateWithURL(o as CFURL, "public.heic" as CFString, 1, nil)!
  CGImageDestinationAddImage(w, i, [kCGImageDestinationEmbedThumbnail: true, kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary); CGImageDestinationFinalize(w); return o }
func run(_ us: [URL], _ n: Int, _ conc: Int, _ always: Bool) -> (Double, Int) {
  let q = OperationQueue(); q.maxConcurrentOperationCount = conc; var px = 0; let l = NSLock(); let t = now()
  for k in 0..<n { q.addOperation { autoreleasepool {
    let s = CGImageSourceCreateWithURL(us[k % us.count] as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary)!
    var o: [CFString: Any] = [kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceShouldCacheImmediately: true]
    if always { o[kCGImageSourceCreateThumbnailFromImageAlways] = true; o[kCGImageSourceThumbnailMaxPixelSize] = 512 }
    let i = CGImageSourceCreateThumbnailAtIndex(s, 0, o as CFDictionary); l.lock(); px = max(px, i?.width ?? 0); l.unlock() } } }
  q.waitUntilAllOperationsAreFinished(); return (Double(n)/((now()-t)/1000), px) }
_ = run(src, 4, 1, true)
for c in [1, 2, 3, 4, 6, 8, 14] { let r = run(src, 60, c, true); print(String(format: "HEIC 12MP -> 512px, %2d at once: %.0f img/s", c, r.0)) }
for c in [1, 4, 14] { let r = run(emb, 600, c, false); print(String(format: "HEIC embedded preview (%dpx), %2d at once: %.0f img/s", r.1, c, r.0)) }
