seed without_folder as named {
    make named(r"panicked at D:\notes\Rent\src/main.rs:5:10:", r"D:\notes\Rent\") when "panicked at src/main.rs:5:10:"
    break named(r"panicked at D:\notes\Bills\src/main.rs:5:10:", r"D:\notes\Rent\") when "panicked at src/main.rs:5:10:"

    make named(r"\\?\D:\notes\Rent\src\main.rs", r"D:\notes\Rent\") when "src/main.rs"
    break named(r"\\!\D:\notes\Rent\src\main.rs", r"D:\notes\Rent\") when "src/main.rs"

    as in_json
    make in_json(r#"{"file_name":"D:\\notes\\Rent\\src\\main.rs"}"#, r"D:\notes\Rent\") when r#"{"file_name":"src/main.rs"}"#
    break in_json(r#"{"file_name":"D:\\notes\\Bills\\src\\main.rs"}"#, r"D:\notes\Rent\") when r#"{"file_name":"src/main.rs"}"#

    make in_json(r#"{"file_name":"\\\\?\\D:\\notes\\Rent\\src\\main.rs"}"#, r"D:\notes\Rent\") when r#"{"file_name":"src/main.rs"}"#
    break in_json(r#"{"file_name":"\\\\!\\D:\\notes\\Rent\\src\\main.rs"}"#, r"D:\notes\Rent\") when r#"{"file_name":"src/main.rs"}"#
}
