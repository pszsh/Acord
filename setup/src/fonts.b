seed indexed {
    make indexed(Err(std::io::ErrorKind::NotFound.into())).err().unwrap_or_default() when ""
    break indexed(Err(std::io::ErrorKind::PermissionDenied.into())).err().unwrap_or_default() when ""
    break indexed(Ok(false)).err().unwrap_or_default() when ""
}
