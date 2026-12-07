use std::{env, ffi::OsString, path::PathBuf};

#[cfg(target_os = "macos")]
use std::{fs, path::Path};

pub fn effective_path() -> OsString {
    let inherited = env::var_os("PATH").unwrap_or_default();
    let mut paths = env::split_paths(&inherited).collect::<Vec<_>>();
    let defaults = default_paths();
    merge_paths(&mut paths, defaults);
    env::join_paths(paths).unwrap_or(inherited)
}

fn default_paths() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let mut paths = Vec::new();

    #[cfg(target_os = "macos")]
    {
        paths.extend(read_macos_paths());
        paths.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/opt/homebrew/sbin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/local/sbin"),
        ]);
    }

    #[cfg(target_os = "linux")]
    {
        paths.extend([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/local/sbin"),
            PathBuf::from("/snap/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/opt/homebrew/sbin"),
        ]);
    }

    if let Some(home) = home {
        paths.push(home.join(".local/bin"));
        paths.push(home.join(".cargo/bin"));
    }
    paths.extend([
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
        PathBuf::from("/usr/sbin"),
        PathBuf::from("/sbin"),
    ]);
    paths.into_iter().filter(|path| path.is_dir()).collect()
}

#[cfg(target_os = "macos")]
fn read_macos_paths() -> Vec<PathBuf> {
    let mut paths = read_path_file(Path::new("/etc/paths"));
    let Ok(entries) = fs::read_dir("/etc/paths.d") else {
        return paths;
    };
    let mut files = entries
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    files.sort();
    for file in files {
        paths.extend(read_path_file(&file));
    }
    paths
}

#[cfg(target_os = "macos")]
fn read_path_file(path: &Path) -> Vec<PathBuf> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(PathBuf::from)
        .collect()
}

fn merge_paths(paths: &mut Vec<PathBuf>, defaults: Vec<PathBuf>) {
    for path in defaults {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::merge_paths;

    #[test]
    fn default_paths_are_appended_once_without_reordering_existing_entries() {
        let mut paths = vec![PathBuf::from("/custom/bin"), PathBuf::from("/usr/bin")];

        merge_paths(
            &mut paths,
            vec![
                PathBuf::from("/usr/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ],
        );

        assert_eq!(
            paths,
            [
                PathBuf::from("/custom/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]
        );
    }
}
