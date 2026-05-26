import Cocoa

// static strong ref prevents the weakly-held delegate from early release
enum AcordAppMain {
    static let delegate = AppDelegate()
}

let app = NSApplication.shared
app.delegate = AcordAppMain.delegate
app.setActivationPolicy(.regular)
app.activate(ignoringOtherApps: true)
app.run()
_ = AcordAppMain.delegate  // keep alive past app.run()
