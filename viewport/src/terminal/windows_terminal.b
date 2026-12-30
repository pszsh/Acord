let value = |name: &str| (name == "SystemRoot").then(|| "C:\\Windows".to_string())
let settings = r##"{
    // the shell that opens first
    "defaultProfile": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}",
    "profiles": {
        "defaults": { "cursorShape": "underscore", "colorScheme": "Night" },
        "list": [
            { "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}", "commandline": "%SystemRoot%\\System32\\powershell.exe -NoLogo", },
            { "guid": "{2c4de342-38b7-51cf-b940-2309a097f518}", "name": "Ubuntu", "source": "Windows.Terminal.Wsl", "cursorShape": "bar", "foreground": "#fff" },
        ],
    },
    "schemes": [ { "name": "Day", "red": "#010101" }, { "name": "Night", "red": "#C50F1F", "url": "https://example.org" } ], /* the end */
}"##
let ubuntu = settings.replacen("{61c54bbd-c2c6-5271-96e7-009a87ff44bf}", "{2c4de342-38b7-51cf-b940-2309a097f518}", 1)
let red = Rgb { r: 197, g: 15, b: 31 }
let white = Rgb { r: 255, g: 255, b: 255 }

seed default_profile as asked {
    make asked(settings, &value) when Some(Profile { command: Some("C:\\Windows\\System32\\powershell.exe -NoLogo".to_string()), cursor: Some(CursorShape::Underline), colors: vec![(1usize, red)] })
    break asked(&ubuntu, &value) when Some(Profile { command: Some("C:\\Windows\\System32\\powershell.exe -NoLogo".to_string()), cursor: Some(CursorShape::Underline), colors: vec![(1usize, red)] })

    as in_linux
    make in_linux(&ubuntu, &value) when Some(Profile { command: Some("wsl.exe -d \"Ubuntu\"".to_string()), cursor: Some(CursorShape::Beam), colors: vec![(1usize, red), (256, white)] })
    break in_linux(&ubuntu.replace("Windows.Terminal.Wsl", "Git"), &value) when Some(Profile { command: Some("wsl.exe -d \"Ubuntu\"".to_string()), cursor: Some(CursorShape::Beam), colors: vec![(1usize, red), (256, white)] })
}
