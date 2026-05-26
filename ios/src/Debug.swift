import Foundation

/// conditional diagnostic logging for the iOS shell.
@inline(__always)
func dlog(_ message: @autoclosure () -> String, file: StaticString = #file, line: UInt = #line) {
    #if DEBUG
    let stem = (("\(file)" as NSString).lastPathComponent as NSString).deletingPathExtension
    print("[Acord] \(stem):\(line) — \(message())")
    #endif
}
