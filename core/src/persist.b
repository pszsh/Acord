seed without_lookup_prefix as plain {
    make plain(r"\\?\C:\fresh\pickup.a") when r"C:\fresh\pickup.a"
    break plain(r"\\?\UNC\server\notes\pickup.a") when r"C:\fresh\pickup.a"

    make plain(r"\\?\UNC\server\notes") when r"\\?\UNC\server\notes"
    break plain(r"\\?\D:\notes") when r"\\?\UNC\server\notes"
}
