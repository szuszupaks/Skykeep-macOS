import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Letöltött fotó átalakítása a Macen (ImageIO): JPG-be és/vagy kisebb méretre. Az eredeti
/// fájl megmarad, az átalakított mellé kerül; a metaadatok (dátum, hely, fényképező) átjönnek,
/// a kép elforgatása beleég, a fájl dátuma az eredetié. Videót nem érint.
enum PhotoConvert {
    /// Leállítás a futó átalakításhoz.
    final class Stop: @unchecked Sendable {
        private let lock = NSLock()
        private var stopped = false
        func stop() { lock.withLock { stopped = true } }
        var isStopped: Bool { lock.withLock { stopped } }
    }

    /// Az átalakítás eredménye egy fájlra.
    enum Outcome { case made, skipped, failed }

    /// `path` mellé egy JPG (`jpg`) és/vagy legfeljebb `maxPixel` hosszabb oldalú (0: eredeti)
    /// változat. Ha semmi nem változna (már JPG és nincs kicsinyítés), nem ír semmit.
    static func convert(_ path: String, jpg: Bool, maxPixel: Int) -> Outcome {
        let url = URL(fileURLWithPath: path)
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              CGImageSourceGetCount(source) > 0,
              let typeId = CGImageSourceGetType(source) as String?,
              let type = UTType(typeId), type.conforms(to: .image),
              var props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        else { return .skipped }

        let width = props[kCGImagePropertyPixelWidth] as? Int ?? 0
        let height = props[kCGImagePropertyPixelHeight] as? Int ?? 0
        let long = max(width, height)
        guard long > 0 else { return .skipped }
        let shrink = maxPixel > 0 && maxPixel < long
        let toJPEG = jpg && !type.conforms(to: .jpeg)
        guard shrink || toJPEG else { return .skipped }

        let outType: UTType = jpg ? .jpeg : type
        let supported = CGImageDestinationCopyTypeIdentifiers() as? [String] ?? []
        guard supported.contains(outType.identifier) else { return .failed }

        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: shrink ? maxPixel : long,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return .failed
        }

        // Az elforgatás beleégett a képbe: a metaadat már egyenesnek mondja.
        props[kCGImagePropertyOrientation] = 1
        if var tiff = props[kCGImagePropertyTIFFDictionary] as? [CFString: Any] {
            tiff[kCGImagePropertyTIFFOrientation] = 1
            props[kCGImagePropertyTIFFDictionary] = tiff
        }
        props.removeValue(forKey: kCGImagePropertyPixelWidth)
        props.removeValue(forKey: kCGImagePropertyPixelHeight)
        props[kCGImageDestinationLossyCompressionQuality] = 0.9

        let stem = url.deletingPathExtension().lastPathComponent + (shrink ? " (\(maxPixel) px)" : "")
        let ext = jpg ? "jpg" : url.pathExtension
        let made = (try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date
        // Ugyanide újra letöltve: a korábban elkészült változat (az eredeti dátumával) marad.
        let earlier = url.deletingLastPathComponent().appendingPathComponent("\(stem).\(ext)")
        if let made, let there = (try? FileManager.default.attributesOfItem(atPath: earlier.path))?[.modificationDate] as? Date,
           abs(there.timeIntervalSince(made)) < 2 {
            return .skipped
        }
        let target = free(url.deletingLastPathComponent(), stem, ext)
        let part = target.appendingPathExtension("part")
        try? FileManager.default.removeItem(at: part)
        guard let dest = CGImageDestinationCreateWithURL(part as CFURL, outType.identifier as CFString, 1, nil) else {
            return .failed
        }
        CGImageDestinationAddImage(dest, image, props as CFDictionary)
        guard CGImageDestinationFinalize(dest) else {
            try? FileManager.default.removeItem(at: part)
            return .failed
        }
        do {
            try FileManager.default.moveItem(at: part, to: target)
        } catch {
            try? FileManager.default.removeItem(at: part)
            return .failed
        }
        if let made {
            try? FileManager.default.setAttributes([.modificationDate: made], ofItemAtPath: target.path)
        }
        return .made
    }

    /// `stem.ext`, vagy ha foglalt, `stem 2.ext`, `stem 3.ext` …
    private static func free(_ dir: URL, _ stem: String, _ ext: String) -> URL {
        var n = 1
        while true {
            let name = n == 1 ? "\(stem).\(ext)" : "\(stem) \(n).\(ext)"
            let url = dir.appendingPathComponent(name)
            if !FileManager.default.fileExists(atPath: url.path) { return url }
            n += 1
        }
    }
}
