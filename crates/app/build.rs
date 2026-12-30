//! Windows takes a program's icon, and the name the Task Manager shows, from inside the program.

fn main() -> std::io::Result<()> {
    println!("cargo::rerun-if-changed=assets/windows/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/windows/icon.ico")
        .set("ProductName", "Para Send")
        .set("FileDescription", "Para Send")
        .compile()?;
    Ok(())
}
