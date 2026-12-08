use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    // Compile a tiny silent Windows GUI-subsystem stub with a hidden Win32 HWND window
    // so Discord's native game scanner recognizes the OS process immediately without showing any popup.
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let stub_src = out_dir.join("game_stub.rs");
    let stub_exe = out_dir.join("game_stub.exe");

    let code = r#"
#![windows_subsystem = "windows"]
use std::ffi::c_void;
use std::ptr::{null, null_mut};

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: *mut c_void,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        dw_ex_style: u32,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: u32,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        h_wnd_parent: *mut c_void,
        h_menu: *mut c_void,
        h_instance: *mut c_void,
        lp_param: *mut c_void,
    ) -> *mut c_void;
    fn DefWindowProcW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
    fn GetMessageW(lp_msg: *mut Msg, h_wnd: *mut c_void, w_msg_filter_min: u32, w_msg_filter_max: u32) -> i32;
    fn TranslateMessage(lp_msg: *const Msg) -> i32;
    fn DispatchMessageW(lp_msg: *const Msg) -> isize;
}

unsafe extern "system" fn wnd_proc(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn main() {
    unsafe {
        let class_name: Vec<u16> = "NekoQuestNativeGameWnd\0".encode_utf16().collect();
        let win_title: Vec<u16> = "Game\0".encode_utf16().collect();
        let wc = WndClassW {
            style: 0,
            lpfn_wnd_proc: wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: null_mut(),
            h_icon: null_mut(),
            h_cursor: null_mut(),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
        // WS_POPUP (0x80000000) without WS_VISIBLE -> creates real Win32 HWND with zero taskbar/screen popup
        let _hwnd = CreateWindowExW(
            0x00000080, // WS_EX_TOOLWINDOW
            class_name.as_ptr(),
            win_title.as_ptr(),
            0x80000000, // WS_POPUP (hidden)
            -32000,
            -32000,
            1,
            1,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
"#;
    fs::write(&stub_src, code).expect("failed to write stub source");

    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let status = Command::new(rustc)
        .args([
            stub_src.to_str().unwrap(),
            "-O",
            "-C",
            "strip=symbols",
            "-o",
            stub_exe.to_str().unwrap(),
        ])
        .status()
        .expect("failed to compile game stub");
    assert!(status.success(), "game_stub.exe compilation failed");

    let windows_manifest = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>"#;

    tauri_build::try_build(
        tauri_build::Attributes::new().windows_attributes(
            tauri_build::WindowsAttributes::new().app_manifest(windows_manifest),
        ),
    )
    .expect("failed to run tauri-build");
}
