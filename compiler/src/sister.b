seed with_room as room {
    make room(Some("glibc.malloc.check=1")) when "glibc.malloc.check=1:glibc.rtld.optional_static_tls=65536"
    break room(None) when "glibc.malloc.check=1:glibc.rtld.optional_static_tls=65536"
}
