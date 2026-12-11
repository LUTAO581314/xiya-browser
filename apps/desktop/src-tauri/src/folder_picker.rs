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
        Err("原生目录选择器仅在 Windows 桌面版提供，请手动输入扩展路径。".to_string())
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
        Err("原生媒体文件选择器仅在 Windows 桌面版提供。".to_string())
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
