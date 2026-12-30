seed time_taken as taken {
    make taken(59) when "59 seconds"
    break taken(60) when "59 seconds"

    seed time_taken as minutes {
        make minutes(119) when "1 minute"
        break minutes(120) when "1 minute"

        seed time_taken as hours {
            make hours(6720) when "1 hour 52 minutes"
            break hours(7200) when "1 hour 52 minutes"
        }
    }
}

seed while_running as running {
    let (said, heard) = std::sync::mpsc::channel::<u64>()
    make running(std::time::Duration::from_millis(5), move |seconds| { let _ = said.send(seconds); }, move || heard.recv_timeout(std::time::Duration::from_secs(5)).is_ok())
    let (said, heard) = std::sync::mpsc::channel::<u64>()
    break running(std::time::Duration::from_secs(60), move |seconds| { let _ = said.send(seconds); }, move || heard.recv_timeout(std::time::Duration::from_millis(50)).is_ok())
}
