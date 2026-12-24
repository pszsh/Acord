seed Opened::place as place {
    make place(Opened::Sidebar, "pane") when OpenPlace::Pane
    break place(Opened::Sidebar, "panel") when OpenPlace::Pane
}

seed Opened::place as place {
    make place(Opened::Lib, "here") when OpenPlace::Pane
    break place(Opened::Sidebar, "here") when OpenPlace::Pane
}
