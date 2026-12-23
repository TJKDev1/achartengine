//! Installed fonts on native hosts (feature `system-fonts`, ADR 0061).
//!
//! Call [`Catalog::discover`] and [`crate::FontRegistry::with_system_fonts`] at setup.
//! Both read files. Share the resulting registry between measurement and drawing.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::PreparedFont;
use crate::registry::weight_rank;

use fontdb::{Database, FaceInfo, Source, Stretch, Style};
use skrifa::Font;

/// A snapshot of installed faces. Registry selections cache prepared faces here.
#[derive(Debug)]
pub struct Catalog {
    faces: Vec<Face>,
    // Indirection preserves the catalog’s Freeze auto trait.
    prepared: Box<Mutex<PreparedFaces>>,
}

type PreparedFaces = BTreeMap<(PathBuf, u32), PreparedFont>;

/// A handle borrowed from a [`Catalog`]. Two faces can have the same names and weight.
#[derive(Debug)]
pub struct Face {
    path: PathBuf,
    index: u32,
    metadata: FaceMetadata,
}

#[derive(Debug, PartialEq, Eq)]
struct FaceMetadata {
    families: Vec<String>,
    weight: u16,
    post_script: String,
    stretch: Stretch,
    style: Style,
}

impl Catalog {
    /// Scans standard font directories and, on macOS, files registered with Core Text.
    ///
    /// Unreadable files and directories are skipped. The result can be empty, including on
    /// platforms where fontdb knows no directories. Scan again to pick up newly installed fonts.
    #[must_use]
    pub fn discover() -> Self {
        let mut db = Database::new();
        db.load_system_fonts();
        #[cfg(target_os = "macos")]
        if let Some(descriptors) =
            core_text::font_collection::create_for_all_families().get_descriptors()
        {
            load_font_paths(
                &mut db,
                descriptors.iter().filter_map(|font| font.font_path()),
            );
        }
        Self::from_database(&db)
    }

    /// Lists faces by family names, weight and PostScript name, then file path and face index.
    #[must_use]
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// Finds a face by any family name, comparing names in Unicode lowercase.
    ///
    /// Prefers normal width, then upright style, then the CSS weight match.
    /// Ties go to the first face in [`Self::faces`]. Returns `None` for an unknown family.
    #[must_use]
    pub fn find(&self, family: &str, weight: u16) -> Option<&Face> {
        let family = family.to_lowercase();
        self.faces
            .iter()
            .filter(|face| {
                face.families()
                    .iter()
                    .any(|name| name.to_lowercase() == family)
            })
            .min_by_key(|face| {
                (
                    face.metadata.stretch != Stretch::Normal,
                    face.metadata.style != Style::Normal,
                    weight_rank(weight, face.weight()),
                )
            })
    }

    pub(crate) fn prepared(&self, family: &str, weight: u16) -> Option<PreparedFont> {
        let face = self.find(family, weight)?;
        // Aliases and nearby requested weights can select the same collection face.
        let key = (face.path.clone(), face.index);
        let cache = || self.prepared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(font) = cache().get(&key) {
            return Some(font.clone());
        }
        let font = PreparedFont::new(face.load()?);
        // Another thread may have loaded the same face while we read the file.
        Some(cache().entry(key).or_insert(font).clone())
    }

    fn from_database(db: &Database) -> Self {
        let mut faces: Vec<_> = db
            .faces()
            .filter_map(|face| {
                let Source::File(path) = &face.source else {
                    return None;
                };
                Some(Face {
                    path: path.clone(),
                    index: face.index,
                    metadata: FaceMetadata::from(face),
                })
            })
            .collect();
        // Directory iteration order varies even between scans of the same files.
        faces.sort_unstable_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        Self {
            faces,
            prepared: Box::default(),
        }
    }
}

impl Face {
    /// Family names in the font, with US English first when present.
    #[must_use]
    pub fn families(&self) -> &[String] {
        &self.metadata.families
    }

    /// Numeric weight reported by the font (400 for regular).
    #[must_use]
    pub fn weight(&self) -> u16 {
        self.metadata.weight
    }

    /// Zero-based index in the collection, or zero for a single font.
    #[must_use]
    pub fn index(&self) -> u32 {
        self.index
    }

    /// Reads this face into an owned skrifa font.
    ///
    /// Returns `None` if the file is unreadable, skrifa can't open it, or the names, weight,
    /// width or style at this index changed. Matching metadata lets you load updated bytes.
    #[must_use]
    pub fn load(&self) -> Option<Font> {
        let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(fs::read(&self.path).ok()?);
        // A collection can change between discovery and selection. Check the same bytes
        // skrifa will own so a reordered collection can't silently select a different family.
        let mut db = Database::new();
        db.load_font_source(Source::Binary(Arc::clone(&bytes)));
        let current = db.faces().find(|face| face.index == self.index)?;
        if FaceMetadata::from(current) != self.metadata {
            return None;
        }
        Font::new(bytes, self.index)
    }

    fn sort_key(&self) -> (&[String], u16, &str, &std::path::Path, u32) {
        (
            self.families(),
            self.weight(),
            &self.metadata.post_script,
            &self.path,
            self.index,
        )
    }
}

impl From<&FaceInfo> for FaceMetadata {
    fn from(face: &FaceInfo) -> Self {
        Self {
            families: face.families.iter().map(|(name, _)| name.clone()).collect(),
            weight: face.weight.0,
            stretch: face.stretch,
            style: face.style,
            post_script: face.post_script_name.clone(),
        }
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn load_font_paths(db: &mut Database, paths: impl IntoIterator<Item = PathBuf>) {
    use std::collections::BTreeSet;

    // Core Text can report a different path to a file in the directory scan.
    let mut seen: BTreeSet<_> = db
        .faces()
        .filter_map(|face| {
            let Source::File(path) = &face.source else {
                return None;
            };
            file_id(path)
        })
        .collect();
    // Several descriptors can point to one collection. fontdb reads every face in one pass.
    for path in paths {
        if let Some(id) = file_id(&path)
            && seen.insert(id)
        {
            drop(db.load_font_file(path));
        }
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn file_id(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    let file = fs::metadata(path).ok()?;
    file.is_file().then(|| (file.dev(), file.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::INTER;

    #[cfg(unix)]
    #[test]
    fn registered_paths_add_each_new_font_file_once() {
        let dir = std::env::temp_dir().join(format!("achart-font-paths-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let scanned = dir.join("a.ttf");
        let alias = dir.join("alias.ttf");
        let registered = dir.join("b.ttf");
        let missing = dir.join("missing.ttf");
        fs::write(&scanned, INTER).unwrap();
        fs::hard_link(&scanned, &alias).unwrap();
        fs::write(&registered, INTER).unwrap();

        assert_eq!(file_id(&dir), None);
        assert_eq!(file_id(&missing), None);
        let mut db = Database::new();
        db.load_font_file(&scanned).unwrap();
        load_font_paths(
            &mut db,
            [
                alias,
                missing,
                dir.clone(),
                registered.clone(),
                registered.clone(),
            ],
        );
        let catalog = Catalog::from_database(&db);
        fs::remove_dir_all(dir).unwrap();
        let [first, second] = catalog.faces() else {
            panic!("expected two distinct files: {catalog:?}");
        };
        assert_eq!(first.path, scanned);
        assert_eq!(second.path, registered);
    }

    fn face(weight: u16) -> Face {
        Face {
            path: PathBuf::new(),
            index: 0,
            metadata: FaceMetadata {
                families: vec!["Example".into(), "Échantillon".into()],
                weight,
                post_script: String::new(),
                stretch: Stretch::Normal,
                style: Style::Normal,
            },
        }
    }

    #[test]
    fn lookup_matches_any_family_name_in_unicode_lowercase() {
        let catalog = Catalog {
            prepared: Box::default(),
            faces: vec![face(400)],
        };
        assert_eq!(
            catalog.find("éCHANTILLON", 400).map(Face::weight),
            Some(400)
        );
        assert!(catalog.find("Other", 400).is_none());
    }

    #[test]
    fn lookup_prefers_normal_width_then_upright_style_then_weight() {
        let mut narrow = face(400);
        narrow.metadata.stretch = Stretch::Condensed;
        let mut italic = face(500);
        italic.metadata.style = Style::Italic;
        let mut catalog = Catalog {
            prepared: Box::default(),
            faces: vec![narrow, italic],
        };
        assert_eq!(catalog.find("Example", 400).map(Face::weight), Some(500));
        catalog.faces.push(face(600));
        assert_eq!(catalog.find("Example", 400).map(Face::weight), Some(600));
    }

    #[test]
    fn lookup_prefers_exact_weights_and_follows_css_for_missing_weights() {
        for (requested, available, expected) in [
            (300, [299, 300, 301], 300),
            (400, [399, 400, 401], 400),
            (500, [499, 500, 501], 500),
            (700, [699, 700, 701], 700),
            (300, [100, 200, 301], 200),
            (400, [399, 500, 501], 500),
            (450, [400, 501, 600], 400),
            (500, [300, 400, 501], 400),
            (700, [699, 800, 900], 800),
        ] {
            let catalog = Catalog {
                prepared: Box::default(),
                faces: available.into_iter().map(face).collect(),
            };
            assert_eq!(
                catalog.find("Example", requested).map(Face::weight),
                Some(expected),
                "requested {requested} from {available:?}",
            );
        }
    }

    #[test]
    fn selections_reuse_installed_faces_until_an_app_family_overrides_them() {
        use crate::{FontId, FontRegistry};
        use achart_draw::theme::GenericFamily;

        let mut db = Database::new();
        db.load_font_file("fonts/Inter-Regular.ttf").unwrap();
        let catalog = Catalog::from_database(&db);
        let mut registry = FontRegistry::new().unwrap();
        let names = ["Inter".into()];
        let builtin = registry.select_with_system(&names, 400, &catalog);
        assert_eq!(builtin.fonts().first().unwrap().id(), FontId::INTER);
        assert!(catalog.prepared.lock().unwrap().is_empty());

        let installed = catalog.prepared("Inter", 400).unwrap();
        assert_ne!(installed.id(), FontId::INTER);
        assert_eq!(catalog.prepared("INTER", 600).unwrap().id(), installed.id());
        let mut renamed = INTER.to_vec();
        rename_inter(&mut renamed);
        let path =
            std::env::temp_dir().join(format!("achart-selection-{}.ttf", std::process::id()));
        fs::write(&path, renamed).unwrap();
        db.load_font_file(&path).unwrap();
        let catalog = Catalog::from_database(&db);
        let names = ["Xnter".into()];
        assert_eq!(registry.select(&names, 400).missing_families(), ["Xnter"]);
        let selected = registry.select_with_system(&names, 400, &catalog);
        fs::remove_file(path).unwrap();
        assert!(selected.missing_families().is_empty());
        let first = selected.fonts().first().unwrap().id();
        assert_ne!(first, FontId::INTER);
        let cached = registry.select_with_system(&names, 500, &catalog);
        assert_eq!(cached.fonts().first().unwrap().id(), first);

        registry.register("Xnter", 900, GenericFamily::Ui, installed.clone());
        let overridden = registry.select_with_system(&names, 400, &catalog);
        assert_eq!(overridden.fonts().first().unwrap().id(), installed.id());
        assert_eq!(selected.fonts().first().unwrap().id(), first);
    }

    /// A catalog with one family at 400 and 700, which answers to the names `Example`,
    /// `Échantillon` and `Mono`.
    fn regular_and_bold() -> Catalog {
        let mut catalog = Catalog {
            faces: Vec::new(),
            prepared: Box::default(),
        };
        // Each weight has a cached instance of its own, so the test needs no installed fonts.
        for weight in [400, 700] {
            let mut face = face(weight);
            face.metadata.families.push("Mono".into());
            face.path = format!("{weight}.ttf").into();
            let font = PreparedFont::new(Font::new(INTER, 0).unwrap());
            catalog
                .prepared
                .lock()
                .unwrap()
                .insert((face.path.clone(), 0), font);
            catalog.faces.push(face);
        }
        catalog
    }

    #[test]
    fn snapshot_keeps_only_requested_names_and_weights() {
        use crate::{FontId, FontRegistry};
        use achart_draw::theme::GenericFamily;

        let catalog = regular_and_bold();
        let base = FontRegistry::new().unwrap();
        let mut snapshot = base.with_system_fonts(
            &catalog,
            [
                ("Échantillon", 450),
                ("éCHANTILLON", 600),
                ("Unknown", 450),
                ("mono", 450),
            ],
        );
        let names = ["échantillon".into()];
        for (request, matched, built_in) in [
            (
                450,
                400,
                [FontId::INTER_MEDIUM, FontId::INTER, FontId::INTER_SEMIBOLD],
            ),
            (
                600,
                700,
                [FontId::INTER_SEMIBOLD, FontId::INTER, FontId::INTER_MEDIUM],
            ),
        ] {
            let selected = snapshot.select(&names, request);
            assert!(selected.missing_families().is_empty());
            let expected = catalog.prepared("Example", matched).unwrap();
            let ids: Vec<_> = selected.fonts().iter().map(PreparedFont::id).collect();
            assert_eq!(ids[0], expected.id());
            assert_eq!(ids[1..], built_in);
        }
        for (name, weight, built_in) in [
            ("échantillon", 400, FontId::INTER),
            ("Example", 450, FontId::INTER_MEDIUM),
            ("Unknown", 450, FontId::INTER_MEDIUM),
            ("mono", 450, FontId::INTER_MEDIUM),
            ("Mono", 450, FontId::INTER_MEDIUM),
        ] {
            let selected = snapshot.select(&[name.into()], weight);
            assert_eq!(selected.missing_families(), [name]);
            assert_eq!(selected.fonts().len(), 3, "only the built-in faces");
            assert_eq!(selected.fonts().first().unwrap().id(), built_in);
        }
        let app = PreparedFont::new(Font::new(INTER, 0).unwrap());
        snapshot.register("Échantillon", 900, GenericFamily::Mono, app.clone());
        assert_eq!(
            snapshot.select(&names, 450).fonts().first().unwrap().id(),
            app.id()
        );
    }

    #[test]
    fn rebuilding_replaces_installed_matches_and_preserves_registrations() {
        use crate::{FontId, FontRegistry};
        use achart_draw::theme::GenericFamily;

        let mut bytes = INTER.to_vec();
        rename_inter(&mut bytes);
        let path = std::env::temp_dir().join(format!("achart-snapshot-{}.ttf", std::process::id()));
        fs::write(&path, bytes).unwrap();
        let mut db = Database::new();
        db.load_font_file(&path).unwrap();
        db.load_font_file("fonts/Inter-Regular.ttf").unwrap();
        let catalog = Catalog::from_database(&db);
        let mut base = FontRegistry::new().unwrap();
        let app = PreparedFont::new(Font::new(INTER, 0).unwrap());
        base.register("App", 400, GenericFamily::Mono, app.clone());
        let snapshot = base.with_system_fonts(&catalog, [("Inter", 600), ("Xnter", 600)]);
        fs::remove_file(path).unwrap();
        assert_eq!(catalog.prepared.lock().unwrap().len(), 1);
        let names = ["Xnter".into(), "App".into(), "Inter".into()];
        let empty = Catalog::from_database(&Database::new());
        let rebuilt = snapshot.with_system_fonts(&catalog, []);
        let refreshed = snapshot.with_system_fonts(&empty, [("Xnter", 600)]);
        for selected in [
            base.select(&names, 600),
            rebuilt.select(&names, 600),
            refreshed.select(&names, 600),
            snapshot.select_with_system(&names, 600, &empty),
        ] {
            assert_eq!(selected.missing_families(), ["Xnter"]);
            let ids: Vec<_> = selected.fonts().iter().map(PreparedFont::id).collect();
            assert_eq!(
                ids,
                [
                    app.id(),
                    FontId::INTER_SEMIBOLD,
                    FontId::INTER,
                    FontId::INTER_MEDIUM
                ]
            );
        }
        let installed = catalog.prepared("Xnter", 600).unwrap().id();
        drop(catalog);
        let selected = snapshot.select(&names, 600);
        assert!(selected.missing_families().is_empty());
        assert_eq!(selected.fonts().first().unwrap().id(), installed);
    }

    #[test]
    fn duplicate_faces_keep_their_own_files_and_indices() {
        let dir = std::env::temp_dir().join(format!("achart-text-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let single = dir.join("a.ttf");
        let collection = dir.join("b.ttc");
        fs::write(&single, INTER).unwrap();
        fs::write(&collection, inter_collection()).unwrap();

        let mut db = Database::new();
        db.load_font_file(&collection).unwrap();
        db.load_font_file(&single).unwrap();
        let catalog = Catalog::from_database(&db);
        let [a, first, second] = catalog.faces() else {
            panic!("expected three faces: {catalog:?}");
        };
        assert_eq!(a.families(), ["Inter"]);
        assert_eq!(a.weight(), 400);
        assert_eq!(a.index(), 0);
        assert_eq!(first.index(), 0);
        assert_eq!(second.index(), 1);
        assert!(first.load().is_some());
        // Break only the first directory. Loading index one must still succeed.
        let mut changed = inter_collection();
        changed.get_mut(12..16).unwrap().fill(0xff);
        fs::write(&collection, changed).unwrap();
        assert!(first.load().is_none());
        let loaded = second.load().unwrap();
        fs::remove_file(&collection).unwrap();
        assert!(second.load().is_none());
        assert_eq!(loaded.units_per_em(), 2048);
        assert!(a.load().is_some());

        // Replace the family with a different UTF-16 name in a still readable font.
        let mut changed = INTER.to_vec();
        rename_inter(&mut changed);
        fs::write(&single, changed).unwrap();
        let mut updated = Database::new();
        updated.load_fonts_dir(&dir);
        let fresh = Catalog::from_database(&updated);
        let replacement = fresh.faces().first().unwrap();
        assert_eq!(replacement.families(), ["Xnter"]);
        assert!(replacement.load().is_some());
        assert!(a.load().is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    fn rename_inter(changed: &mut [u8]) {
        let name = b"\0I\0n\0t\0e\0r";
        for (start, window) in INTER.windows(name.len()).enumerate() {
            if window == name {
                *changed.get_mut(start + 1).unwrap() = b'X';
            }
        }
    }

    fn inter_collection() -> Vec<u8> {
        // Put both face directories after the original tables so their absolute offsets
        // still point at Inter's tables. The collection header replaces the old directory.
        let mut bytes = INTER.to_vec();
        let count = u16::from_be_bytes(INTER.get(4..6).unwrap().try_into().unwrap());
        let directory = INTER.get(..12 + usize::from(count) * 16).unwrap();
        bytes
            .get_mut(..12)
            .unwrap()
            .copy_from_slice(b"ttcf\0\x01\0\0\0\0\0\x02");
        for slot in [12..16, 16..20] {
            let offset = u32::try_from(bytes.len()).unwrap();
            bytes
                .get_mut(slot)
                .unwrap()
                .copy_from_slice(&offset.to_be_bytes());
            bytes.extend_from_slice(directory);
        }
        bytes
    }
}
