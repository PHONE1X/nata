//! Optional, explicit initial provisioning for the user's separate Polish module.
//! Never read, replace or follow a pre-existing key file.
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
pub fn standard() -> Result<PathBuf, String> {
    let p = PathBuf::from(std::env::var_os("HOME").ok_or("HOME не задан")?);
    if !p.is_absolute() {
        return Err("HOME не абсолютный путь".into());
    }
    Ok(p.join(".config/opencode/keys/google-aistudio.key"))
}
pub fn provision(path: &Path, key: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("Не указан каталог ключа")?;
    let real = fs::canonicalize(parent)
        .map_err(|_| "Каталог ключей не найден. GUI не создаёт каталоги OpenCode.")?;
    if real != parent {
        return Err("Каталог с символическими ссылками не используется.".into());
    }
    if fs::metadata(parent)
        .map_err(|_| "Не удалось проверить каталог ключей")?
        .permissions()
        .mode()
        & 0o022
        != 0
    {
        return Err("Каталог ключей доступен на запись группе/другим пользователям.".into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&real)
        .map_err(|_| "Не удалось создать временный файл ключа")?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|_| "Не удалось ограничить права файла")?;
    tmp.write_all(key.as_bytes())
        .and_then(|_| tmp.write_all(b"\n"))
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| "Не удалось записать ключ")?;
    tmp.persist_noclobber(path)
        .map_err(|_| "Файл уже существует или недоступен. Существующий ключ не заменён.")?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| "Файл создан, синхронизация каталога не подтверждена")?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_overwrite_or_follow() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("google-aistudio.key");
        provision(&p, "synthetic-one").unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(provision(&p, "synthetic-two").is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "synthetic-one\n");
        let s = d.path().join("link");
        std::os::unix::fs::symlink(&p, &s).unwrap();
        assert!(provision(&s, "synthetic-two").is_err());
    }
}
