#[tauri::command]
pub async fn choose_extension_folder(window: tauri::Window) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let (reply, result) = tokio::sync::oneshot::channel();
        let parent = window.clone();
        window
            .run_on_main_thread(move || {
                let selected = parent
                    .hwnd()
                    .map_err(|error| format!("无法获取目录选择器的父窗口：{error}"))
                    .and_then(native::choose_directory);
                let _ = reply.send(selected);
            })
            .map_err(|error| format!("无法打开目录选择器：{error}"))?;
        result.await.map_err(|_| "目录选择器已关闭".to_string())?
    }

    #[cfg(not(windows))]
    {
        let _ = window;
        tokio::task::spawn_blocking(|| portable::choose(false))
            .await
            .map_err(|error| format!("目录选择器失败：{error}"))?
            .map(|paths| paths.into_iter().next())
    }
}

#[tauri::command]
pub async fn choose_media_files(window: tauri::Window) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        let (reply, result) = tokio::sync::oneshot::channel();
        let parent = window.clone();
        window
            .run_on_main_thread(move || {
                let selected = parent
                    .hwnd()
                    .map_err(|error| format!("无法获取文件选择器的父窗口：{error}"))
                    .and_then(native::choose_media_files);
                let _ = reply.send(selected);
            })
            .map_err(|error| format!("无法打开文件选择器：{error}"))?;
        result.await.map_err(|_| "文件选择器已关闭".to_string())?
    }

    #[cfg(not(windows))]
    {
        let _ = window;
        tokio::task::spawn_blocking(|| portable::choose(true))
            .await
            .map_err(|error| format!("文件选择器失败：{error}"))?
    }
}

#[cfg(windows)]
mod native {
    use windows::core::{w, HRESULT};
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, IShellItemArray, FOS_ALLOWMULTISELECT,
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    struct ComApartment;

    impl Drop for ComApartment {
        fn drop(&mut self) {
            // This guard only exists after a successful initialization on this UI thread.
            unsafe { CoUninitialize() };
        }
    }

    pub fn choose_directory(owner: HWND) -> Result<Option<String>, String> {
        // The owner's message loop runs on this thread, and the modal dialog pumps it while open.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                .ok()
                .map_err(dialog_error)?;
            let _apartment = ComApartment;
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(dialog_error)?;
            let options = dialog.GetOptions().map_err(dialog_error)?;
            dialog
                .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .map_err(dialog_error)?;
            dialog
                .SetTitle(w!("选择已解压的扩展文件夹"))
                .map_err(dialog_error)?;

            match dialog.Show(Some(owner)) {
                Ok(()) => {}
                Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                    return Ok(None);
                }
                Err(error) => return Err(dialog_error(error)),
            }

            let item = dialog.GetResult().map_err(dialog_error)?;
            let path = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(dialog_error)?;
            let selected = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            selected
                .map(Some)
                .map_err(|_| "所选文件夹的路径无法读取，请选择其他文件夹。".to_string())
        }
    }

    pub fn choose_media_files(owner: HWND) -> Result<Vec<String>, String> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                .ok()
                .map_err(dialog_error)?;
            let _apartment = ComApartment;
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(dialog_error)?;
            let options = dialog.GetOptions().map_err(dialog_error)?;
            dialog
                .SetOptions(options | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .map_err(dialog_error)?;
            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("视频与图片素材"),
                    pszSpec: w!("*.mp4;*.mov;*.webm;*.mkv;*.avi;*.m4v;*.jpg;*.jpeg;*.png;*.webp;*.gif"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件"),
                    pszSpec: w!("*.*"),
                },
            ];
            let _ = dialog.SetFileTypes(&filters);
            dialog
                .SetTitle(w!("选择待发布视频或图片文件"))
                .map_err(dialog_error)?;

            match dialog.Show(Some(owner)) {
                Ok(()) => {}
                Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                    return Ok(Vec::new());
                }
                Err(error) => return Err(dialog_error(error)),
            }

            let items: IShellItemArray = dialog.GetResults().map_err(dialog_error)?;
            let count = items.GetCount().map_err(dialog_error)?;
            let mut selected = Vec::with_capacity(count as usize);
            for index in 0..count {
                let item = items.GetItemAt(index).map_err(dialog_error)?;
                let path = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(dialog_error)?;
                let text = path.to_string();
                CoTaskMemFree(Some(path.0.cast()));
                let file_path = text
                    .map_err(|_| "所选媒体文件的路径无法读取，请重新选择。".to_string())?;
                selected.push(file_path);
            }
            Ok(selected)
        }
    }

    fn dialog_error(error: windows::core::Error) -> String {
        format!("Windows 文件选择器出错：{error}")
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod portable {
    use std::process::Command;

    // The separator permits ordinary spaces and newlines in selected paths.
    const SEPARATOR: char = '\u{1f}';

    pub fn choose(multiple: bool) -> Result<Vec<String>, String> {
        #[cfg(target_os = "linux")]
        let output = {
            let mut command = Command::new("zenity");
            command.arg("--file-selection");
            if multiple {
                command.args(["--multiple", "--separator=\u{1f}", "--title=选择待发布视频或图片文件"]);
            } else {
                command.args(["--directory", "--title=选择已解压的扩展文件夹"]);
            }
            command.output().map_err(|error| format!("无法打开文件选择器，请安装 zenity：{error}"))?
        };
        #[cfg(target_os = "macos")]
        let output = {
            let script = if multiple {
                "set chosen to choose file with prompt \"选择待发布视频或图片文件\" with multiple selections allowed\nset paths to {}\nrepeat with itemRef in chosen\nset end of paths to POSIX path of itemRef\nend repeat\nset AppleScript's text item delimiters to ASCII character 31\nreturn paths as text"
            } else {
                "return POSIX path of (choose folder with prompt \"选择已解压的扩展文件夹\")"
            };
            Command::new("osascript").args(["-e", script]).output()
                .map_err(|error| format!("无法打开文件选择器：{error}"))?
        };
        if !output.status.success() {
            #[cfg(target_os = "linux")]
            if output.status.code() == Some(1) { return Ok(Vec::new()); }
            #[cfg(target_os = "macos")]
            if String::from_utf8_lossy(&output.stderr).contains("(-128)") { return Ok(Vec::new()); }
            return Err(format!("文件选择器出错：{}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        let text = String::from_utf8(output.stdout)
            .map_err(|_| "所选路径无法转换为文本".to_string())?;
        let text = text.strip_suffix('\n').unwrap_or(&text);
        if text.is_empty() { return Ok(Vec::new()); }
        Ok(if multiple { text.split(SEPARATOR).map(str::to_owned).collect() } else { vec![text.to_owned()] })
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod portable {
    pub fn choose(_: bool) -> Result<Vec<String>, String> {
        Err("当前平台不支持文件选择器".to_string())
    }
}
