use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct ConfigOptions {
    pub disabled: bool,
    pub explicit: Option<PathBuf>,
}

impl ConfigOptions {
    pub fn resolve(&self) -> Option<PathBuf> {
        if self.disabled {
            return None;
        }
        if let Some(path) = &self.explicit {
            return Some(path.clone());
        }
        if let Some(path) = std::env::var_os("OSH_CONFIG") {
            return Some(PathBuf::from(path));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".oshrc"))
    }

    pub fn is_explicit(&self) -> bool {
        self.explicit.is_some() || std::env::var_os("OSH_CONFIG").is_some()
    }
}
