//! `modules/<ModuleId>/` 범위의 설정 저장 통로. 키 하나가 파일 하나다.

use module_api::{ModuleError, ModuleId, Settings};
use std::{cell::RefCell, collections::HashMap, fs, path::PathBuf};

/// 상대 키 하나를 검사한다: 빈 키, 경로 구분자, `.` 과 `..` 은 거절한다.
pub fn validate_setting_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key == "." || key == ".." || key.contains(['/', '\\', ':', '\0']) {
        return Err(format!("허용하지 않는 설정 키 `{key}`"));
    }
    Ok(())
}

/// 메모리 설정. 테스트와 임시 실행용.
#[derive(Default)]
pub struct MemorySettings {
    values: RefCell<HashMap<String, String>>,
}

impl MemorySettings {
    pub fn with(values: &[(&str, &str)]) -> Self {
        let s = Self::default();
        for (k, v) in values {
            s.values
                .borrow_mut()
                .insert((*k).to_string(), (*v).to_string());
        }
        s
    }
}

impl Settings for MemorySettings {
    fn read(&self, key: &str) -> Result<Option<String>, ModuleError> {
        validate_setting_key(key)?;
        Ok(self.values.borrow().get(key).cloned())
    }
    fn write(&self, key: &str, value: &str) -> Result<(), ModuleError> {
        validate_setting_key(key)?;
        self.values
            .borrow_mut()
            .insert(key.to_string(), value.to_string());
        Ok(())
    }
}

/// `<root>/modules/<ModuleId>/<key>` 파일에 값을 저장한다.
pub struct FileSettings {
    dir: PathBuf,
}

impl FileSettings {
    pub fn new(root: impl Into<PathBuf>, module: ModuleId) -> Self {
        Self {
            dir: root.into().join("modules").join(module.0),
        }
    }
    pub fn dir(&self) -> &PathBuf {
        &self.dir
    }
}

impl Settings for FileSettings {
    fn read(&self, key: &str) -> Result<Option<String>, ModuleError> {
        validate_setting_key(key)?;
        match fs::read_to_string(self.dir.join(key)) {
            Ok(v) => Ok(Some(v.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("설정 `{key}` 읽기 실패: {e}")),
        }
    }
    fn write(&self, key: &str, value: &str) -> Result<(), ModuleError> {
        validate_setting_key(key)?;
        fs::create_dir_all(&self.dir).map_err(|e| format!("설정 폴더 생성 실패: {e}"))?;
        // 임시 파일에 쓴 뒤 바꿔 넣어 실패해도 기존 값을 유지한다.
        let tmp = self.dir.join(format!(".{key}.tmp"));
        fs::write(&tmp, value).map_err(|e| format!("설정 `{key}` 저장 실패: {e}"))?;
        fs::rename(&tmp, self.dir.join(key)).map_err(|e| format!("설정 `{key}` 저장 실패: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_settings_round_trip_and_reject_escape() {
        let root =
            std::env::temp_dir().join(format!("module-host-settings-{}", std::process::id()));
        let s = FileSettings::new(&root, ModuleId("m"));
        assert_eq!(s.read("flag").unwrap(), None);
        s.write("flag", "true").unwrap();
        assert_eq!(s.read("flag").unwrap().as_deref(), Some("true"));
        assert!(s.write("../x", "1").is_err());
        assert!(s.read("..").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn memory_settings() {
        let s = MemorySettings::with(&[("a", "false")]);
        assert_eq!(s.read("a").unwrap().as_deref(), Some("false"));
        assert!(s.write("a/b", "x").is_err());
    }
}
