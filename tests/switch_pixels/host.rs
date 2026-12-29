// Injected only in the temporary platform copy. Surface creation stays unchanged.
pub(super) fn discover() -> Option<Host> {
    thread_local! {
        static TEST:Host=unsafe {
            let title=format!("BreezePixelTest-{}\0",std::env::var("PIXEL_TOKEN").unwrap());
            let title:Vec<_>=title.encode_utf16().collect();
            let parent=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW,
                w!("STATIC"),title.as_ptr(),WS_POPUP|WS_CLIPCHILDREN,24,48,640,180,null_mut(),null_mut(),null_mut(),null());
            assert!(!parent.is_null());
            let child=|| CreateWindowExW(0,w!("STATIC"),null(),WS_CHILD,0,0,1,1,parent,null_mut(),null_mut(),null());
            let worker=child();
            let icons=child();
            assert!(!icons.is_null() && !worker.is_null());
            SetWindowPos(icons,HWND_TOP,0,0,1,1,SWP_NOACTIVATE);
            ShowWindow(parent,SW_SHOWNOACTIVATE);
            Host {parent,icons,worker,explorer:std::process::id()}
        };
    }
    Some(TEST.with(|h| *h))
}
