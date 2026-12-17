use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::{
    UnpackScope, LOCAL_STATE_FILE, LOCAL_STATE_TMP_FILE, UNPACK_BACKUP_DIR, UNPACK_COMMITTED,
    UNPACK_STAGE_DIR,
};

const UNPACK_COMMITTED_TMP: &str = ".xiya-unpack-committed.tmp";
const UNPACK_BACKUP_READY: &str = ".xiya-backup-ready";
const UNPACK_LOCAL_STATE_ABSENT: &str = ".xiya-local-state-absent";

pub(super) fn metadata_if_exists(path: &Path) -> std::io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn remove_path(path: &Path) -> std::io::Result<bool> {
    match metadata_if_exists(path)? {
        Some(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(path)?;
            Ok(true)
        }
        Some(_) => {
            fs::remove_file(path)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn is_backup_metadata(name: &OsStr) -> bool {
    name == OsStr::new(UNPACK_BACKUP_READY)
        || name == OsStr::new(UNPACK_LOCAL_STATE_ABSENT)
        || name == OsStr::new(".xiya-backup-ready.tmp")
        || name == OsStr::new(".xiya-local-state-absent.tmp")
        || name == OsStr::new(".xiya-local-state-backup.tmp")
}

fn copy_file_atomically(source: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| "恢复会话文件失败：目标路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("恢复会话目录失败：{error}"))?;
    let mut temp_name = OsString::from(".");
    temp_name.push(dest.file_name().unwrap_or_else(|| OsStr::new("restore")));
    temp_name.push(".xiya-restore-tmp");
    let temp = parent.join(temp_name);
    let _ = remove_path(&temp);
    fs::copy(source, &temp).map_err(|error| format!("恢复会话文件失败：{error}"))?;
    let committed = (|| {
        remove_path(dest).map_err(|error| format!("恢复会话文件失败：{error}"))?;
        fs::rename(&temp, dest).map_err(|error| format!("恢复会话文件失败：{error}"))
    })();
    if committed.is_err() {
        let _ = fs::remove_file(&temp);
    }
    committed
}

fn restore_backup_tree(backup: &Path, user_data_dir: &Path) -> Result<(), String> {
    fn walk(backup: &Path, user_data_dir: &Path, relative: &Path) -> Result<(), String> {
        let source = backup.join(relative);
        let metadata =
            fs::symlink_metadata(&source).map_err(|error| format!("读取解包备份失败：{error}"))?;
        if metadata.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(&source)
                .map_err(|error| format!("读取解包备份失败：{error}"))?
                .collect::<Result<_, _>>()
                .map_err(|error| format!("读取解包备份失败：{error}"))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                if relative.as_os_str().is_empty() && is_backup_metadata(&entry.file_name()) {
                    continue;
                }
                walk(backup, user_data_dir, &relative.join(entry.file_name()))?;
            }
            return Ok(());
        }
        if !metadata.is_file() {
            return Ok(());
        }
        copy_file_atomically(&source, &user_data_dir.join(relative))
    }

    let absent_marker = backup.join(UNPACK_LOCAL_STATE_ABSENT);
    match metadata_if_exists(&absent_marker)
        .map_err(|error| format!("读取解包备份失败：{error}"))?
    {
        Some(metadata) if metadata.is_file() => {
            let local_state = user_data_dir.join(LOCAL_STATE_FILE);
            remove_path(&local_state).map_err(|error| format!("恢复 Local State 失败：{error}"))?;
        }
        Some(_) => return Err("解包备份中的 Local State 状态标记无效".to_string()),
        None => {}
    }
    walk(backup, user_data_dir, Path::new(""))
}

fn remove_session_paths(user_data_dir: &Path, scope: &UnpackScope) -> Result<(), String> {
    for relative in scope.paths() {
        let path = user_data_dir.join(&relative);
        remove_path(&path).map_err(|error| format!("回滚会话文件失败（{relative}）：{error}"))?;
    }
    Ok(())
}

fn cleanup_committed_unpack(user_data_dir: &Path) -> Result<(), String> {
    let stage = user_data_dir.join(UNPACK_STAGE_DIR);
    let backup = user_data_dir.join(UNPACK_BACKUP_DIR);
    let committed = user_data_dir.join(UNPACK_COMMITTED);
    match metadata_if_exists(&backup).map_err(|error| format!("检查解包备份失败：{error}"))?
    {
        Some(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(&backup).map_err(|error| format!("清理解包备份失败：{error}"))?;
        }
        Some(_) => return Err("解包备份路径不是目录".to_string()),
        None => {}
    }
    match metadata_if_exists(&stage).map_err(|error| format!("检查解包暂存失败：{error}"))?
    {
        Some(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(&stage).map_err(|error| format!("清理解包暂存失败：{error}"))?;
        }
        Some(_) => return Err("解包暂存路径不是目录".to_string()),
        None => {}
    }
    let _ = fs::remove_file(user_data_dir.join(UNPACK_COMMITTED_TMP));
    let _ = fs::remove_file(user_data_dir.join(LOCAL_STATE_TMP_FILE));
    fs::remove_file(&committed).map_err(|error| format!("清理解包完成标记失败：{error}"))
}

fn read_backup_scope(ready: &Path) -> Result<UnpackScope, String> {
    let contents = fs::read(ready).map_err(|error| format!("读取解包备份范围失败：{error}"))?;
    if contents == b"ready" || contents == b"full-session-v1\n" {
        return Ok(UnpackScope::FullSession);
    }
    UnpackScope::from_backup_marker(&contents)
}

/// 若上次解包在替换过程中崩溃，把备份还原回用户目录；若提交标记已落盘，只清理回滚数据。
pub(super) fn recover_interrupted_unpack(user_data_dir: &Path) -> Result<(), String> {
    let stage = user_data_dir.join(UNPACK_STAGE_DIR);
    let backup = user_data_dir.join(UNPACK_BACKUP_DIR);
    let committed = user_data_dir.join(UNPACK_COMMITTED);
    match metadata_if_exists(&committed)
        .map_err(|error| format!("读取解包完成标记失败：{error}"))?
    {
        Some(metadata) if metadata.is_file() => return cleanup_committed_unpack(user_data_dir),
        Some(_) => return Err("解包完成标记不是普通文件".to_string()),
        None => {}
    }
    let _ = fs::remove_file(user_data_dir.join(UNPACK_COMMITTED_TMP));
    match metadata_if_exists(&backup).map_err(|error| format!("读取解包备份失败：{error}"))?
    {
        Some(metadata) if metadata.is_dir() => {
            let ready = backup.join(UNPACK_BACKUP_READY);
            match metadata_if_exists(&ready)
                .map_err(|error| format!("读取解包备份失败：{error}"))?
            {
                Some(metadata) if metadata.is_file() => {
                    let scope = read_backup_scope(&ready)?;
                    remove_session_paths(user_data_dir, &scope)?;
                }
                Some(_) => return Err("解包备份完成标记无效".to_string()),
                None => {}
            }
            restore_backup_tree(&backup, user_data_dir)?;
            match metadata_if_exists(&stage)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
            {
                Some(metadata) if metadata.is_dir() => {
                    fs::remove_dir_all(&stage)
                        .map_err(|error| format!("清理解包暂存失败：{error}"))?;
                }
                Some(_) => return Err("解包暂存路径不是目录".to_string()),
                None => {}
            }
            fs::rename(&backup, &stage).map_err(|error| format!("清理解包备份失败：{error}"))?;
            fs::remove_dir_all(&stage).map_err(|error| format!("清理解包备份失败：{error}"))?;
        }
        Some(_) => return Err("解包备份路径不是目录".to_string()),
        None => {
            match metadata_if_exists(&stage)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
            {
                Some(metadata) if metadata.is_dir() => {
                    fs::remove_dir_all(&stage)
                        .map_err(|error| format!("清理解包暂存失败：{error}"))?;
                }
                Some(_) => return Err("解包暂存路径不是目录".to_string()),
                None => {}
            }
        }
    }
    let _ = fs::remove_file(user_data_dir.join(LOCAL_STATE_TMP_FILE));
    Ok(())
}

fn move_scope_to_backup(
    user_data_dir: &Path,
    backup: &Path,
    scope: &UnpackScope,
) -> Result<(), String> {
    for relative in scope.paths() {
        let existing = user_data_dir.join(&relative);
        if metadata_if_exists(&existing)
            .map_err(|error| format!("读取旧会话文件失败（{relative}）：{error}"))?
            .is_none()
        {
            continue;
        }
        let dest = backup.join(&relative);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("创建解包备份目录失败：{error}"))?;
        }
        if metadata_if_exists(&dest)
            .map_err(|error| format!("读取旧解包备份失败：{error}"))?
            .is_some()
        {
            remove_path(&dest).map_err(|error| format!("清理旧解包备份失败：{error}"))?;
        }
        fs::rename(&existing, &dest).map_err(|error| format!("备份旧会话文件失败：{error}"))?;
    }
    Ok(())
}

fn backup_local_state(user_data_dir: &Path, backup: &Path) -> Result<(), String> {
    let source = user_data_dir.join(LOCAL_STATE_FILE);
    let metadata = match fs::symlink_metadata(&source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let temp = backup.join(".xiya-local-state-absent.tmp");
            let marker = backup.join(UNPACK_LOCAL_STATE_ABSENT);
            let _ = fs::remove_file(&temp);
            if let Err(error) = fs::write(&temp, b"absent") {
                let _ = fs::remove_file(&temp);
                return Err(format!("记录 Local State 状态失败：{error}"));
            }
            if let Err(error) = fs::rename(&temp, &marker) {
                let _ = fs::remove_file(&temp);
                return Err(format!("记录 Local State 状态失败：{error}"));
            }
            return Ok(());
        }
        Err(error) => return Err(format!("读取 Local State 失败：{error}")),
    };
    if !metadata.is_file() {
        return Err("本地 Local State 不是普通文件，无法安全备份".to_string());
    }
    let dest = backup.join(LOCAL_STATE_FILE);
    let temp = backup.join(".xiya-local-state-backup.tmp");
    let _ = fs::remove_file(&temp);
    if let Err(error) = fs::copy(&source, &temp) {
        let _ = fs::remove_file(&temp);
        return Err(format!("备份 Local State 失败：{error}"));
    }
    if let Err(error) = fs::rename(&temp, &dest) {
        let _ = fs::remove_file(&temp);
        return Err(format!("备份 Local State 失败：{error}"));
    }
    Ok(())
}

fn write_backup_ready_marker(backup: &Path, scope: &UnpackScope) -> Result<(), String> {
    let temp = backup.join(".xiya-backup-ready.tmp");
    let ready = backup.join(UNPACK_BACKUP_READY);
    let _ = fs::remove_file(&temp);
    let contents = match scope {
        UnpackScope::FullSession => b"full-session-v1\n".to_vec(),
        UnpackScope::CookieDatabases(databases) => {
            let mut contents = b"cookie-db-v1\n".to_vec();
            for database in databases {
                contents.extend_from_slice(database.as_bytes());
                contents.push(b'\n');
            }
            contents
        }
    };
    if let Err(error) = fs::write(&temp, contents) {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包备份完成失败：{error}"));
    }
    if let Err(error) = fs::rename(&temp, &ready) {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包备份完成失败：{error}"));
    }
    Ok(())
}

fn write_commit_marker(user_data_dir: &Path) -> Result<(), String> {
    let temp = user_data_dir.join(UNPACK_COMMITTED_TMP);
    let committed = user_data_dir.join(UNPACK_COMMITTED);
    let _ = fs::remove_file(&temp);
    if let Err(error) = fs::write(&temp, b"ok") {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包完成失败：{error}"));
    }
    if let Err(error) = fs::rename(&temp, &committed) {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包完成失败：{error}"));
    }
    Ok(())
}

fn commit_stage(stage: &Path, user_data_dir: &Path) -> Result<Vec<String>, String> {
    fn walk(
        stage: &Path,
        user_data_dir: &Path,
        relative: &Path,
        written: &mut Vec<String>,
    ) -> Result<(), String> {
        let source = stage.join(relative);
        if relative.as_os_str().is_empty() {
            let mut entries: Vec<_> = fs::read_dir(&source)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
                .collect::<Result<_, _>>()
                .map_err(|error| format!("读取解包暂存失败：{error}"))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                walk(stage, user_data_dir, Path::new(&entry.file_name()), written)?;
            }
            return Ok(());
        }
        let metadata =
            fs::symlink_metadata(&source).map_err(|error| format!("读取解包暂存失败：{error}"))?;
        if metadata.is_dir() {
            fs::create_dir_all(user_data_dir.join(relative))
                .map_err(|error| format!("创建快照目录失败：{error}"))?;
            let mut entries: Vec<_> = fs::read_dir(&source)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
                .collect::<Result<_, _>>()
                .map_err(|error| format!("读取解包暂存失败：{error}"))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                walk(
                    stage,
                    user_data_dir,
                    &relative.join(entry.file_name()),
                    written,
                )?;
            }
            return Ok(());
        }
        if !metadata.is_file() {
            return Ok(());
        }
        let dest = user_data_dir.join(relative);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("创建快照目录失败：{error}"))?;
        }
        remove_path(&dest).map_err(|error| format!("替换会话文件失败：{error}"))?;
        fs::rename(&source, &dest).map_err(|error| format!("提交会话文件失败：{error}"))?;
        let relative_name = relative.to_string_lossy().replace('\\', "/");
        written.push(relative_name);
        Ok(())
    }

    let mut written = Vec::new();
    if stage.is_dir() {
        walk(stage, user_data_dir, Path::new(""), &mut written)?;
    }
    Ok(written)
}

pub(super) fn apply_staged_session<F>(
    user_data_dir: &Path,
    stage: &Path,
    scope: &UnpackScope,
    local_os_key: Option<&[u8]>,
    finalize: F,
) -> Result<Vec<String>, String>
where
    F: FnOnce(&Path, Option<&[u8]>) -> Result<(), String>,
{
    let backup = user_data_dir.join(UNPACK_BACKUP_DIR);
    let swapped = (|| {
        fs::create_dir_all(&backup).map_err(|error| format!("创建解包备份失败：{error}"))?;
        move_scope_to_backup(user_data_dir, &backup, scope)?;
        if matches!(scope, UnpackScope::FullSession) {
            backup_local_state(user_data_dir, &backup)?;
        }
        write_backup_ready_marker(&backup, scope)?;
        let written = commit_stage(stage, user_data_dir)?;
        finalize(user_data_dir, local_os_key)?;
        write_commit_marker(user_data_dir)?;
        Ok(written)
    })();

    match swapped {
        Ok(written) => {
            // 所有关键操作已成功，提交标记已落盘；清理失败时保留标记供下次启动继续清理。
            let _ = cleanup_committed_unpack(user_data_dir);
            Ok(written)
        }
        Err(error) => match recover_interrupted_unpack(user_data_dir) {
            Ok(()) => Err(error),
            Err(recovery_error) => Err(format!(
                "{error}；自动恢复旧会话失败，备份已保留在 {}：{recovery_error}",
                backup.display()
            )),
        },
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::super::{pack_session, unpack_session_with};
    use super::*;
    use std::path::PathBuf;

    fn test_root(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("xiya-session-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn packed_session(root: &Path, cookies: &[u8], history: Option<&[u8]>) -> Vec<u8> {
        let source = root.join("source");
        fs::create_dir_all(source.join("Default")).unwrap();
        let conn = rusqlite::Connection::open(source.join("Default/Cookies")).unwrap();
        conn.execute_batch(
            "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cookies (host_key, value, encrypted_value) VALUES ('example.test', ?1, X'')",
            [String::from_utf8_lossy(cookies).as_ref()],
        )
        .unwrap();
        if let Some(history) = history {
            fs::write(source.join("Default/History"), history).unwrap();
        }
        pack_session(&source).unwrap().0
    }

    #[test]
    fn unpack_rolls_back_session_and_local_state_when_finalize_fails() {
        let root = test_root("rollback");
        let target = root.join("target");
        let bytes = packed_session(&root, b"fresh-cookies", Some(b"fresh-history"));
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"old-local-state").unwrap();

        let error = unpack_session_with(&target, &bytes, |dir, _| {
            fs::write(dir.join("Default/Cookies"), b"new-cookies").unwrap();
            fs::write(dir.join("Default/History"), b"new-history").unwrap();
            fs::write(dir.join(LOCAL_STATE_FILE), b"broken-local-state").unwrap();
            Err("模拟关键恢复步骤失败".to_string())
        })
        .expect_err("finalize failure must fail the unpack");

        assert!(
            error.contains("模拟关键恢复步骤失败"),
            "unexpected error: {error}"
        );
        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert_eq!(
            fs::read(target.join(LOCAL_STATE_FILE)).unwrap(),
            b"old-local-state"
        );
        assert!(!target.join("Default/History").exists());
        assert!(!target.join(UNPACK_BACKUP_DIR).exists());
        assert!(!target.join(UNPACK_STAGE_DIR).exists());
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rollback_removes_local_state_created_during_failed_unpack() {
        let root = test_root("absent-state");
        let target = root.join("target");
        let bytes = packed_session(&root, b"fresh-cookies", None);
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();

        unpack_session_with(&target, &bytes, |dir, _| {
            fs::write(dir.join(LOCAL_STATE_FILE), b"new-local-state").unwrap();
            Err("模拟密钥导入失败".to_string())
        })
        .expect_err("finalize failure must fail the unpack");

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert!(!target.join(LOCAL_STATE_FILE).exists());
        assert!(!target.join(UNPACK_BACKUP_DIR).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unpack_keeps_backup_when_rollback_fails() {
        let root = test_root("rollback-failed");
        let target = root.join("target");
        let bytes = packed_session(&root, b"fresh-cookies", None);
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();

        let error = unpack_session_with(&target, &bytes, |dir, _| {
            fs::remove_dir_all(dir.join("Default")).unwrap();
            fs::write(dir.join("Default"), b"block-rollback").unwrap();
            Err("模拟关键恢复步骤失败".to_string())
        })
        .expect_err("finalize failure must fail the unpack");

        assert!(
            error.contains("模拟关键恢复步骤失败"),
            "unexpected error: {error}"
        );
        assert!(
            error.contains("自动恢复旧会话失败"),
            "unexpected error: {error}"
        );
        let backup = target.join(UNPACK_BACKUP_DIR);
        assert!(backup.join(UNPACK_BACKUP_READY).is_file());
        assert_eq!(
            fs::read(backup.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn partial_backup_restores_moved_entries_and_keeps_unmoved_originals() {
        let root = test_root("partial-backup");
        let target = root.join("target");
        fs::create_dir_all(target.join("Default/Local Storage/leveldb")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(target.join("Default/History"), b"old-history").unwrap();
        fs::write(
            target.join("Default/Local Storage/leveldb/000001.ldb"),
            b"old-leveldb",
        )
        .unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"old-local-state").unwrap();

        // 模拟备份阶段只移动了 Cookies，尚未写入 ready 标记。
        let backup = target.join(UNPACK_BACKUP_DIR);
        fs::create_dir_all(backup.join("Default")).unwrap();
        fs::rename(
            target.join("Default/Cookies"),
            backup.join("Default/Cookies"),
        )
        .unwrap();
        let stage = target.join(UNPACK_STAGE_DIR);
        fs::create_dir_all(stage.join("Default")).unwrap();
        fs::write(stage.join("Default/Cookies"), b"staged-cookies").unwrap();

        recover_interrupted_unpack(&target).unwrap();

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert_eq!(
            fs::read(target.join("Default/History")).unwrap(),
            b"old-history"
        );
        assert_eq!(
            fs::read(target.join("Default/Local Storage/leveldb/000001.ldb")).unwrap(),
            b"old-leveldb"
        );
        assert_eq!(
            fs::read(target.join(LOCAL_STATE_FILE)).unwrap(),
            b"old-local-state"
        );
        assert!(!backup.exists());
        assert!(!stage.exists());
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_unpack_restores_ready_backup_and_discards_new_files() {
        let root = test_root("recover-ready");
        let target = root.join("target");
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"old-local-state").unwrap();

        let backup = target.join(UNPACK_BACKUP_DIR);
        fs::create_dir_all(backup.join("Default")).unwrap();
        fs::rename(
            target.join("Default/Cookies"),
            backup.join("Default/Cookies"),
        )
        .unwrap();
        fs::copy(target.join(LOCAL_STATE_FILE), backup.join(LOCAL_STATE_FILE)).unwrap();
        fs::write(backup.join(UNPACK_BACKUP_READY), b"ready").unwrap();

        fs::write(target.join("Default/Cookies"), b"new-cookies").unwrap();
        fs::write(target.join("Default/History"), b"new-history").unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"broken-local-state").unwrap();
        let stage = target.join(UNPACK_STAGE_DIR);
        fs::create_dir_all(stage.join("Default")).unwrap();
        fs::write(stage.join("Default/History"), b"staged-history").unwrap();

        recover_interrupted_unpack(&target).unwrap();

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert_eq!(
            fs::read(target.join(LOCAL_STATE_FILE)).unwrap(),
            b"old-local-state"
        );
        assert!(!target.join("Default/History").exists());
        assert!(!backup.exists());
        assert!(!stage.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn committed_unpack_discards_backup_instead_of_rolling_back() {
        let root = test_root("committed");
        let target = root.join("target");
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"new-cookies").unwrap();
        let backup = target.join(UNPACK_BACKUP_DIR);
        fs::create_dir_all(backup.join("Default")).unwrap();
        fs::write(backup.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(backup.join(UNPACK_BACKUP_READY), b"ready").unwrap();
        fs::write(target.join(UNPACK_COMMITTED), b"ok").unwrap();

        recover_interrupted_unpack(&target).unwrap();

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"new-cookies"
        );
        assert!(!backup.exists());
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }
}
