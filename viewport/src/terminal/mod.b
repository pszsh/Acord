let wait = |milliseconds: u64| std::thread::sleep(std::time::Duration::from_millis(milliseconds))
let started = |folder: &str, typed: &'static [u8]| {
    let shell = tty::Shell::new("/bin/sh".to_string(), Vec::new())
    let terminal = Terminal::running(Some(shell), &Profile::default(), Path::new(folder), Arc::new(|| {})).unwrap()
    wait(300u64)
    terminal.write(typed)
    wait(300u64)
    terminal
}

seed whereabouts::shell_folder as at {
    make at(&started("/", b"cd /usr\r").front) when Some(std::path::PathBuf::from("/usr"))
    break at(&started("/", b"ls /usr\r").front) when Some(std::path::PathBuf::from("/usr"))

    as while_running
    make while_running(&started("/usr", b"sleep 5\r").front) when None
    break while_running(&started("/usr", b"sleep 0\r").front) when None

    as own_shell
    let own = Terminal::spawn(Path::new("/usr/share"), Arc::new(|| {})).unwrap()
    wait(2500u64)
    make own_shell(&own.front) when Some(std::path::PathBuf::from("/usr/share"))
    own.write(b"cd /\r".as_slice())
    wait(700u64)
    break own_shell(&own.front) when Some(std::path::PathBuf::from("/usr/share"))
}
