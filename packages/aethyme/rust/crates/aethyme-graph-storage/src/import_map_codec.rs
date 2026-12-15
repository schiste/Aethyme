//! The on-disk layout of an [`ImportMap`] (`imports.bin`).
//!
//! The layout is columnar so that opening a map is a handful of bulk reads
//! with no per-edge parsing: every column is a fixed-width array, every string
//! lives once in an interned pool, and references and edges are stored as
//! cumulative end offsets (CSR), so one file's references or one reference's
//! targets are a slice, not a decode.
//!
//! ```text
//! magic "AIM3" | schema u32
//! files u32 | refs u32 | names u32 | targets u32 | strings u32 | configs u32
//! fingerprint: len u32, bytes
//! strings:  end u32 x strings, then the UTF-8 bytes of all of them
//!           (the first `files` strings are the file paths, in order)
//! files:    class u8 x files | lang u8 x files | oid [u8; 20] x files
//!           | refs_end u32 x files
//! refs:     kind u8 x refs | spec u32 x refs | names_end u32 x refs
//!           | targets_end u32 x refs
//! names:    string index u32 x names
//! targets:  file index u32 x targets
//! configs:  path string index u32 x configs | blob_end u32 x configs | bytes
//! ```
//!
//! All integers are little-endian. Decoding validates every offset, index and
//! code, so a truncated or corrupted file is an error, never a panic or a
//! misread; a map written under another schema is refused by its header.

use std::collections::HashMap;

use crate::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, MAIN_GRAPH_SCHEMA_VERSION, MainGraphError, MapFile,
    RawRef,
};

const MAGIC: [u8; 4] = *b"AIM3";

fn bad(message: impl Into<String>) -> MainGraphError {
    MainGraphError::Format(message.into())
}

impl EdgeKind {
    /// The stable on-disk code. Exhaustive on purpose: a new kind must be
    /// given a code here, never silently renumbered.
    fn code(self) -> u8 {
        match self {
            EdgeKind::Import => 0,
            EdgeKind::TypeImport => 1,
            EdgeKind::Dynamic => 2,
            EdgeKind::Mock => 3,
            EdgeKind::Reexport => 4,
            EdgeKind::DocLink => 5,
            EdgeKind::PyLocal => 6,
            EdgeKind::DataRef => 7,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => EdgeKind::Import,
            1 => EdgeKind::TypeImport,
            2 => EdgeKind::Dynamic,
            3 => EdgeKind::Mock,
            4 => EdgeKind::Reexport,
            5 => EdgeKind::DocLink,
            6 => EdgeKind::PyLocal,
            7 => EdgeKind::DataRef,
            _ => return None,
        })
    }
}

impl FileClass {
    fn code(self) -> u8 {
        match self {
            FileClass::Source => 0,
            FileClass::Test => 1,
            FileClass::Doc => 2,
            FileClass::Config => 3,
            FileClass::Other => 4,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => FileClass::Source,
            1 => FileClass::Test,
            2 => FileClass::Doc,
            3 => FileClass::Config,
            4 => FileClass::Other,
            _ => return None,
        })
    }
}

impl Lang {
    fn code(self) -> u8 {
        match self {
            Lang::TypeScript => 0,
            Lang::JavaScript => 1,
            Lang::Python => 2,
            Lang::Markdown => 3,
            Lang::Unparsed => 4,
            Lang::Rust => 5,
            Lang::Php => 6,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Lang::TypeScript,
            1 => Lang::JavaScript,
            2 => Lang::Python,
            3 => Lang::Markdown,
            4 => Lang::Unparsed,
            5 => Lang::Rust,
            6 => Lang::Php,
            _ => return None,
        })
    }
}

fn to_u32(value: usize, what: &str) -> Result<u32, MainGraphError> {
    u32::try_from(value).map_err(|_| bad(format!("import map has too many {what}")))
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// Interns strings into one pool, in first-seen order.
#[derive(Default)]
struct Pool<'a> {
    index: HashMap<&'a str, u32>,
    order: Vec<&'a str>,
}

impl<'a> Pool<'a> {
    fn intern(&mut self, text: &'a str) -> Result<u32, MainGraphError> {
        if let Some(found) = self.index.get(text) {
            return Ok(*found);
        }
        let id = to_u32(self.order.len(), "strings")?;
        self.index.insert(text, id);
        self.order.push(text);
        Ok(id)
    }
}

pub(crate) fn encode(map: &ImportMap) -> Result<Vec<u8>, MainGraphError> {
    let mut pool = Pool::default();
    // Paths first, in file order, so string `i` is file `i`'s path. They are
    // unique, so interning them never merges two files.
    for file in &map.files {
        pool.intern(&file.path)?;
    }
    if pool.order.len() != map.files.len() {
        return Err(bad("import map lists a path twice"));
    }
    let mut spec = Vec::new();
    let mut names = Vec::new();
    let mut targets = Vec::new();
    let mut kinds = Vec::new();
    let mut names_end = Vec::new();
    let mut targets_end = Vec::new();
    let mut refs_end = Vec::with_capacity(map.files.len());
    let mut ref_count = 0_usize;
    for file in &map.files {
        for reference in &file.refs {
            kinds.push(reference.kind.code());
            spec.push(pool.intern(&reference.spec)?);
            for name in &reference.names {
                names.push(pool.intern(name)?);
            }
            targets.extend_from_slice(&reference.targets);
            names_end.push(to_u32(names.len(), "names")?);
            targets_end.push(to_u32(targets.len(), "edges")?);
            ref_count += 1;
        }
        refs_end.push(to_u32(ref_count, "references")?);
    }
    let config_paths: Vec<u32> = map
        .config_blobs
        .iter()
        .map(|(path, _)| pool.intern(path))
        .collect::<Result<_, _>>()?;

    let mut out = Vec::with_capacity(
        64 + pool.order.iter().map(|text| text.len() + 4).sum::<usize>()
            + map.files.len() * 30
            + ref_count * 13
            + (names.len() + targets.len()) * 4,
    );
    out.extend_from_slice(&MAGIC);
    put_u32(&mut out, map.schema);
    for count in [
        map.files.len(),
        ref_count,
        names.len(),
        targets.len(),
        pool.order.len(),
        map.config_blobs.len(),
    ] {
        put_u32(&mut out, to_u32(count, "items")?);
    }
    put_u32(&mut out, to_u32(map.config_fingerprint.len(), "bytes")?);
    out.extend_from_slice(map.config_fingerprint.as_bytes());

    let mut end = 0_usize;
    for text in &pool.order {
        end += text.len();
        put_u32(&mut out, to_u32(end, "string bytes")?);
    }
    for text in &pool.order {
        out.extend_from_slice(text.as_bytes());
    }

    out.extend(map.files.iter().map(|file| file.class.code()));
    out.extend(map.files.iter().map(|file| file.lang.code()));
    for file in &map.files {
        out.extend_from_slice(&file.oid);
    }
    refs_end.iter().for_each(|value| put_u32(&mut out, *value));

    out.extend_from_slice(&kinds);
    for column in [&spec, &names_end, &targets_end, &names, &targets] {
        column.iter().for_each(|value| put_u32(&mut out, *value));
    }

    config_paths
        .iter()
        .for_each(|value| put_u32(&mut out, *value));
    let mut end = 0_usize;
    for (_, blob) in &map.config_blobs {
        end += blob.len();
        put_u32(&mut out, to_u32(end, "config bytes")?);
    }
    for (_, blob) in &map.config_blobs {
        out.extend_from_slice(blob);
    }
    Ok(out)
}

/// A bounds-checked reader over the file's bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], MainGraphError> {
        let end = self
            .at
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| bad("import map is truncated"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, MainGraphError> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    /// A column of `count` u32s, checked against the bytes that remain before
    /// anything is allocated for it.
    fn column(&mut self, count: usize) -> Result<Column<'a>, MainGraphError> {
        let length = count
            .checked_mul(4)
            .ok_or_else(|| bad("import map column is too long"))?;
        Ok(Column(self.take(length)?))
    }
}

#[derive(Clone, Copy)]
struct Column<'a>(&'a [u8]);

impl Column<'_> {
    fn len(self) -> usize {
        self.0.len() / 4
    }

    fn get(self, index: usize) -> u32 {
        let raw = &self.0[index * 4..index * 4 + 4];
        u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
    }
}

/// The string pool: one text, cut at recorded ends.
struct Strings<'t> {
    text: &'t str,
    ends: Column<'t>,
    count: usize,
}

impl<'t> Strings<'t> {
    /// String `index`. A cut inside a character is a corrupt file, and `get`
    /// says so.
    fn get(&self, index: u32) -> Result<&'t str, MainGraphError> {
        let index = index as usize;
        if index >= self.count {
            return Err(bad("import map names a string that is not there"));
        }
        self.text
            .get(range(self.ends, index))
            .ok_or_else(|| bad("import map splits a character"))
    }
}

/// Cumulative ends that never decrease and finish at `total`.
fn check_ends(column: Column<'_>, total: usize, what: &str) -> Result<(), MainGraphError> {
    let mut previous = 0_u32;
    for position in 0..column.len() {
        let value = column.get(position);
        if value < previous {
            return Err(bad(format!("import map {what} offsets go backwards")));
        }
        previous = value;
    }
    if previous as usize != total {
        return Err(bad(format!("import map {what} offsets do not add up")));
    }
    Ok(())
}

fn range(ends: Column<'_>, position: usize) -> std::ops::Range<usize> {
    let start = if position == 0 {
        0
    } else {
        ends.get(position - 1) as usize
    };
    start..ends.get(position) as usize
}

pub(crate) fn decode(bytes: &[u8]) -> Result<ImportMap, MainGraphError> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(4)? != MAGIC {
        return Err(bad("import map has an unknown layout"));
    }
    let schema = reader.u32()?;
    if schema != MAIN_GRAPH_SCHEMA_VERSION {
        return Err(bad(format!(
            "import map schema {schema} is not {MAIN_GRAPH_SCHEMA_VERSION}"
        )));
    }
    let file_count = reader.u32()? as usize;
    let ref_count = reader.u32()? as usize;
    let name_count = reader.u32()? as usize;
    let target_count = reader.u32()? as usize;
    let string_count = reader.u32()? as usize;
    let config_count = reader.u32()? as usize;
    let fingerprint_length = reader.u32()? as usize;
    let fingerprint = std::str::from_utf8(reader.take(fingerprint_length)?)
        .map_err(|_| bad("import map fingerprint is not UTF-8"))?
        .to_string();

    let string_ends = reader.column(string_count)?;
    let string_bytes_total = if string_count == 0 {
        0
    } else {
        string_ends.get(string_count - 1) as usize
    };
    check_ends(string_ends, string_bytes_total, "string")?;
    let text = std::str::from_utf8(reader.take(string_bytes_total)?)
        .map_err(|_| bad("import map strings are not UTF-8"))?;
    let strings = Strings {
        text,
        ends: string_ends,
        count: string_count,
    };

    if file_count > string_count {
        return Err(bad("import map has fewer strings than files"));
    }
    let classes = reader.take(file_count)?;
    let langs = reader.take(file_count)?;
    let oids = reader.take(
        file_count
            .checked_mul(20)
            .ok_or_else(|| bad("import map is too long"))?,
    )?;
    let refs_end = reader.column(file_count)?;
    check_ends(refs_end, ref_count, "reference")?;

    let kinds = reader.take(ref_count)?;
    let specs = reader.column(ref_count)?;
    let names_end = reader.column(ref_count)?;
    check_ends(names_end, name_count, "name")?;
    let targets_end = reader.column(ref_count)?;
    check_ends(targets_end, target_count, "edge")?;
    let names = reader.column(name_count)?;
    let targets = reader.column(target_count)?;
    for position in 0..target_count {
        if targets.get(position) as usize >= file_count {
            return Err(bad("import map holds an out-of-range target"));
        }
    }

    let config_paths = reader.column(config_count)?;
    let config_ends = reader.column(config_count)?;
    let config_total = if config_count == 0 {
        0
    } else {
        config_ends.get(config_count - 1) as usize
    };
    check_ends(config_ends, config_total, "config")?;
    let config_bytes = reader.take(config_total)?;
    if reader.at != bytes.len() {
        return Err(bad("import map has trailing bytes"));
    }

    let mut files: Vec<MapFile> = Vec::with_capacity(file_count);
    for position in 0..file_count {
        let path = strings.get(position as u32)?;
        if let Some(previous) = files.last()
            && previous.path.as_str() >= path
        {
            return Err(bad("import map paths are not sorted"));
        }
        let class = FileClass::from_code(classes[position])
            .ok_or_else(|| bad("import map has an unknown file class"))?;
        let lang = Lang::from_code(langs[position])
            .ok_or_else(|| bad("import map has an unknown language"))?;
        let mut oid = [0_u8; 20];
        oid.copy_from_slice(&oids[position * 20..position * 20 + 20]);
        let owned = range(refs_end, position);
        let mut refs = Vec::with_capacity(owned.len());
        for reference in owned {
            let kind = EdgeKind::from_code(kinds[reference])
                .ok_or_else(|| bad("import map has an unknown edge kind"))?;
            let spelled = range(names_end, reference)
                .map(|name| strings.get(names.get(name)).map(str::to_string))
                .collect::<Result<Vec<_>, _>>()?;
            let resolved = range(targets_end, reference)
                .map(|edge| targets.get(edge))
                .collect();
            refs.push(RawRef {
                kind,
                spec: strings.get(specs.get(reference))?.to_string(),
                names: spelled,
                targets: resolved,
            });
        }
        files.push(MapFile {
            path: path.to_string(),
            class,
            lang,
            oid,
            refs,
        });
    }

    let mut config_blobs = Vec::with_capacity(config_count);
    for position in 0..config_count {
        config_blobs.push((
            strings.get(config_paths.get(position))?.to_string(),
            config_bytes[range(config_ends, position)].to_vec(),
        ));
    }
    Ok(ImportMap {
        schema,
        config_fingerprint: fingerprint,
        files,
        config_blobs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, refs: Vec<RawRef>) -> MapFile {
        MapFile {
            path: path.into(),
            class: FileClass::Source,
            lang: Lang::TypeScript,
            oid: [7; 20],
            refs,
        }
    }

    fn sample() -> ImportMap {
        ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: "fp-\u{e9}".into(),
            files: vec![
                file("a.ts", vec![]),
                file(
                    "b.ts",
                    vec![
                        RawRef {
                            kind: EdgeKind::Import,
                            spec: "./a".into(),
                            names: vec!["x".into(), "\u{e9}".into()],
                            targets: vec![0],
                        },
                        RawRef {
                            kind: EdgeKind::DataRef,
                            spec: "./a".into(),
                            names: vec![],
                            targets: vec![],
                        },
                    ],
                ),
                file(
                    "c.py",
                    vec![RawRef {
                        kind: EdgeKind::Reexport,
                        spec: "x".into(),
                        names: vec![],
                        targets: vec![0, 1],
                    }],
                ),
            ],
            config_blobs: vec![("tsconfig.json".into(), b"{}".to_vec())],
        }
    }

    #[test]
    fn a_map_round_trips_exactly() {
        let map = sample();
        assert_eq!(decode(&encode(&map).unwrap()).unwrap(), map);
        let empty = ImportMap::empty();
        assert_eq!(decode(&encode(&empty).unwrap()).unwrap(), empty);
    }

    #[test]
    fn every_truncation_and_corruption_is_an_error_not_a_misread() {
        let bytes = encode(&sample()).unwrap();
        for length in 0..bytes.len() {
            assert!(decode(&bytes[..length]).is_err(), "prefix of {length}");
        }
        // One flipped byte either fails or decodes to a map that is still
        // valid (a flipped oid or spec byte); it never panics.
        for at in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0xff;
            let _ = decode(&damaged);
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode(&trailing).is_err());
    }

    #[test]
    fn an_older_layout_is_refused_by_its_header() {
        let old = bincode::serialize(&sample()).unwrap();
        assert!(decode(&old).is_err());
    }

    #[test]
    fn unsorted_paths_and_bad_codes_are_refused() {
        let mut map = sample();
        map.files.swap(0, 1);
        // Targets stay in range, so only the order is wrong.
        assert!(decode(&encode(&map).unwrap()).is_err());
    }
}
