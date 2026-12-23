//! Read a SerializedFile's object table, then batch only the map objects it describes.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};

const HEADER_BYTES: usize = 48;

pub(crate) fn read_serialized_metadata(
    mut read: impl FnMut(usize, usize) -> Result<Vec<u8>, ParseError>,
) -> Result<SerializedFile, ParseError> {
    let header = read(0, HEADER_BYTES)?;
    let version = u32::from_be_bytes(header[8..12].try_into().unwrap());
    if !(9..=30).contains(&version) {
        return Err(ParseError::MissingLevelSetInfo);
    }
    let offset = if version >= 22 {
        u64::from_be_bytes(header[32..40].try_into().unwrap())
    } else {
        u64::from(u32::from_be_bytes(header[12..16].try_into().unwrap()))
    };
    if !(HEADER_BYTES as u64..=MAX_SERIALIZED_METADATA_BYTES as u64).contains(&offset) {
        return Err(ParseError::Corrupt("SerializedFile metadata range".into()));
    }
    let mut reader = Reader::new(read(0, offset as usize)?, unityfs::UnityVersion::default());
    try_read_serialized(&mut reader)
        .ok_or_else(|| ParseError::Corrupt("SerializedFile metadata".into()))
}

/// Decode a selected object while preserving its original type-tree alignment.
pub(crate) fn read_serialized_object(
    file: &SerializedFile,
    object: &ObjectReader,
    mut bytes: Vec<u8>,
) -> Option<UnityValue> {
    if object.byte_size > MAX_UNITY_OBJECT_BYTES || bytes.len() != object.byte_size {
        return None;
    }
    let padding = object.byte_start % 16;
    if padding > 0 {
        let len = bytes.len();
        bytes.reserve_exact(padding);
        bytes.resize(len + padding, 0);
        bytes.copy_within(..len, padding);
        bytes[..padding].fill(0);
    }
    let object = ObjectReader::new(
        object.path_id,
        object.class_id,
        padding,
        object.byte_size,
        object.serialized_type.clone(),
        object.version,
    );
    let mut reader = Reader::new(bytes, file.unity_version.clone());
    reader.endian = file.endian;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        object.read_typetree(&mut reader, &file.ref_types)
    }))
    .ok()?
    .ok()
}

struct MetadataDocumentInput {
    file: SerializedFile,
    objects: Vec<(usize, Vec<u8>)>,
}

pub(crate) struct LevelSetMetadataInput {
    digest: String,
    documents: Vec<MetadataDocumentInput>,
}

impl LevelSetMetadataInput {
    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    pub(crate) fn parse(self) -> Result<LevelSetMetadata, ParseError> {
        self.documents
            .into_iter()
            .find_map(|document| {
                let file = &document.file;
                collect_level_set_values(document.objects.into_iter().filter_map(
                    |(index, bytes)| {
                        let object = &file.objects[index];
                        read_serialized_object(file, object, bytes)
                            .map(|value| (object.path_id, value))
                    },
                ))
            })
            .ok_or(ParseError::MissingLevelSetInfo)
    }
}

pub(crate) fn read_level_set_metadata_input(
    path: &Path,
) -> Result<LevelSetMetadataInput, ParseError> {
    let file = File::open(path)?;
    let length = usize::try_from(file.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    read_metadata_input(file, length)
}

pub(super) fn read_metadata_input(
    mut source: impl Read + Seek,
    length: usize,
) -> Result<LevelSetMetadataInput, ParseError> {
    let layout = ranges::read_layout(&mut source, length)?;
    let mut digest = Sha256::new();
    let mut documents = Vec::new();
    let mut retained = 0usize;
    let mut last_metadata_error = ParseError::MissingLevelSetInfo;
    for node in &layout.directory {
        let (name, _, len) = node;
        if *len < HEADER_BYTES || is_external_resource_node(name) {
            continue;
        }
        let file = match read_serialized_metadata(|offset, size| {
            ranges::read_ranges(&mut source, &layout, node, &[(offset, Some(size))], None)
                .map(|mut ranges| ranges.remove(0))
        }) {
            Ok(file) => file,
            Err(ParseError::MissingLevelSetInfo) => continue,
            Err(error @ ParseError::Corrupt(_)) => {
                last_metadata_error = error;
                continue;
            }
            Err(error) => return Err(error),
        };
        let candidates: Vec<_> = file
            .objects
            .iter()
            .enumerate()
            .filter(|(_, object)| is_level_metadata_object(object))
            .map(|(index, _)| index)
            .collect();
        if candidates.is_empty() {
            continue;
        }
        retained = candidates
            .iter()
            .try_fold(retained + file.data.len(), |sum, &index| {
                sum.checked_add(file.objects[index].byte_size)
            })
            .filter(|&size| size <= MAX_MAP_METADATA_INPUT_BYTES)
            .ok_or_else(|| ParseError::Corrupt("map metadata too large".into()))?;
        let requests: Vec<_> = candidates
            .iter()
            .map(|&index| {
                let object = &file.objects[index];
                (object.byte_start, Some(object.byte_size))
            })
            .collect();
        let bytes = ranges::read_ranges(&mut source, &layout, node, &requests, None)?;
        // Hash the parse input, not the packing format or unrelated resource bytes.
        digest.update((file.data.len() as u64).to_le_bytes());
        digest.update(&file.data[..]);
        digest.update((bytes.len() as u64).to_le_bytes());
        for chunk in &bytes {
            digest.update((chunk.len() as u64).to_le_bytes());
            digest.update(chunk);
        }
        documents.push(MetadataDocumentInput {
            file,
            objects: candidates.into_iter().zip(bytes).collect(),
        });
    }
    if documents.is_empty() {
        return Err(last_metadata_error);
    }
    Ok(LevelSetMetadataInput {
        digest: format!("{:x}", digest.finalize()),
        documents,
    })
}
