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
    let settings = std::env::temp_dir().join(format!("acord-shell-{}", std::process::id()))
    std::fs::create_dir_all(&settings).unwrap()
    std::fs::write(settings.join(".zshrc"), "").unwrap()
    unsafe { std::env::set_var("ZDOTDIR", &settings) }
    let own = Terminal::spawn(Path::new("/usr/share"), Arc::new(|| {})).unwrap()
    let share = Some(std::path::PathBuf::from("/usr/share"))
    let until = |is_there: bool| (0..100).any(|_| { wait(100u64); (whereabouts::shell_folder(&own.front) == share) == is_there })
    until(true)
    wait(1000u64)
    make own_shell(&own.front) when Some(std::path::PathBuf::from("/usr/share"))
    own.write(b"cd /\r".as_slice())
    until(false)
    break own_shell(&own.front) when Some(std::path::PathBuf::from("/usr/share"))
}
