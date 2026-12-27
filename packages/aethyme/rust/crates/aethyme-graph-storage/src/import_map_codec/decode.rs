//! Reading columns back, validating every offset, index and code.

use super::columns::{check_ends, range};
use super::{MAGIC, Reader, Strings, bad};
use crate::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, MAIN_GRAPH_SCHEMA_VERSION, MainGraphError, MapFile,
    RawRef,
};

impl<'t> Strings<'t> {
    /// String `index`. A cut inside a character is a corrupt file, and `get`
    /// says so.
    pub(super) fn get(&self, index: u32) -> Result<&'t str, MainGraphError> {
        let index = index as usize;
        if index >= self.count {
            return Err(bad("import map names a string that is not there"));
        }
        self.text
            .get(range(self.ends, index))
            .ok_or_else(|| bad("import map splits a character"))
    }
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
