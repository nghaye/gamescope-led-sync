//! Screenshots of this machine shown full screen on the TV, to judge the strip
//! on real images (SPEC §4.4). The strip follows them through the capture, like
//! a game.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

/// What browsers display, without SVG: it can contain scripts.
const TYPES: [(&str, &str); 5] = [
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
];
/// An image is read whole in memory.
const MAX_SIZE: u64 = 64 * 1024 * 1024;

pub struct Trial {
    pub image: String,
    /// Last sign of life of the page.
    pub seen: Instant,
}

#[derive(Debug)]
pub struct Folder {
    pub path: PathBuf,
    /// None at the top: the home directory.
    pub parent: Option<PathBuf>,
    pub folders: Vec<String>,
    pub images: Vec<String>,
}

fn content_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    let (_, name) = TYPES.iter().find(|(e, _)| *e == extension)?;
    Some(name)
}

/// The real path, if the page may see it: without a password, it is open to the
/// whole local network. Links are followed first, so they cannot lead outside.
fn allowed(home: &Path, path: &Path) -> Result<PathBuf, String> {
    let refused = |e| format!("cannot open {}: {e}", path.display());
    let home = home.canonicalize().map_err(refused)?;
    let real = path.canonicalize().map_err(refused)?;
    let inside = real
        .strip_prefix(&home)
        .is_ok_and(|rest| !rest.iter().any(|part| part.as_encoded_bytes()[0] == b'.'));
    if inside {
        Ok(real)
    } else {
        Err("only the visible folders of the home directory can be used".into())
    }
}

pub fn list(home: &Path, path: &Path) -> Result<Folder, String> {
    let path = allowed(home, path)?;
    let entries =
        fs::read_dir(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let (mut folders, mut images) = (Vec::new(), Vec::new());
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(real) = allowed(home, &entry.path()) else {
            continue;
        };
        if real.is_dir() {
            folders.push(name);
        } else if content_type(&entry.path()).is_some() {
            images.push(name);
        }
    }
    folders.sort_by_key(|name| name.to_lowercase());
    images.sort_by_key(|name| name.to_lowercase());
    let parent = path.parent().filter(|p| allowed(home, p).is_ok());
    Ok(Folder {
        parent: parent.map(Path::to_path_buf),
        path,
        folders,
        images,
    })
}

/// The type and the real path of an image.
pub fn find(home: &Path, path: &Path) -> Result<(&'static str, PathBuf), String> {
    let kind = content_type(path).ok_or("this is not an image")?;
    let real = allowed(home, path)?;
    match fs::metadata(&real) {
        Ok(m) if m.is_file() && m.len() <= MAX_SIZE => Ok((kind, real)),
        Ok(_) => Err("this is not an image, or it is too large".into()),
        Err(e) => Err(format!("cannot open {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use {super::*, std::os::unix::fs::symlink};

    #[test]
    fn only_images_in_visible_folders_of_the_home_are_listed() {
        let root = std::env::temp_dir().join(format!("gls-folder-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        for dir in ["home/shots/Été", "home/.secret", "outside"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "home/shots/b.PNG",
            "home/shots/A l'été.jpg",
            "home/shots/notes.txt",
            "home/shots/page.svg",
            "home/.secret/x.png",
            "outside/x.png",
        ] {
            fs::write(root.join(file), "x").unwrap();
        }
        symlink(root.join("outside"), home.join("shots/link")).unwrap();
        symlink(root.join("outside/x.png"), home.join("shots/link.png")).unwrap();

        let shots = list(&home, &home.join("shots")).unwrap();
        assert_eq!(shots.folders, ["Été"]);
        assert_eq!(shots.images, ["A l'été.jpg", "b.PNG"]);
        let top = list(&home, shots.parent.as_ref().unwrap()).unwrap();
        assert_eq!(top.folders, ["shots"]);
        assert!(top.parent.is_none());

        assert_eq!(
            find(&home, &home.join("shots/b.PNG")).unwrap().0,
            "image/png"
        );
        for path in [
            "shots/link.png",
            "shots/../../outside/x.png",
            ".secret/x.png",
            "shots/notes.txt",
            "shots/none.png",
        ] {
            assert!(find(&home, &home.join(path)).is_err(), "{path}");
        }
        for path in ["..", ".secret", "shots/link", "shots/b.PNG"] {
            assert!(list(&home, &home.join(path)).is_err(), "{path}");
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
