fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/riffbox.ico");
        res.compile()
            .expect("failed to compile Windows icon resource");
    }
}
