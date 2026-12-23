//! 从 DIYLevel 的关卡集 `info` 文件里读出元数据。
//!
//! ## 为什么需要解析 AssetBundle
//!
//! `levels/<关卡集>/info` 是个 Unity AssetBundle（UnityFS 容器）。关卡集名、
//! 作者、版本号、关卡列表全部只在里面，文件系统层面只有一个二进制文件。
//! 没有这些字段，地图管理就只能显示一个目录名，做不了版本比较、也做不了
//! 「同一个地图集的升级/降级」。
//!
//! ## 为什么用 `unityfs` 而不是自己写
//!
//! 本项目自己实现过一版，做到「类型表解析正确、字段名全对」但仍然栽在
//! 字段对齐上：Unity 按字段大小对齐（`bool` 之后跳 3 字节），漏一步就会
//! 把填充字节当成长度前缀，读出一个荒谬值后越界。这类细节零散、没有规格
//! 文档，只能靠反复试错，而错一次的表现往往是「解析成功但字段为空」。
//!
//! `unityfs` 是 UnityPy 的 Rust 移植，把 Bundle / SerializedFile / 类型树
//! 三层都封装好了，`read_typetree` 直接返回 `UnityValue` 树。用它比维护
//! 一份自带的对齐逻辑可靠得多。
//!
//! ## 只取需要的字段
//!
//! 完整的 AssetBundle 里有纹理、动画、材质、着色器。这里只读两种
//! ScriptableObject：
//!
//! - `LevelSetInfoSO`：关卡集名（中英）、作者、版本、uid、关卡列表
//! - `LevelInfoSO`：单关卡名（中英）、场景名、订单数区间
//!
//! 按需关卡预览、对象引用与纹理由 level_sets::preview_reader 拥有；扫描不解码图片。
use std::io::{Read, Seek, SeekFrom};
use unityfs::{Reader, SerializedFile, UnityValue, objectreader::ObjectReader};

/// 单次从 bundle 或对象中读取的数据上限。逻辑节点可以大于这个值，但不能一次展开。
pub(crate) const MAX_BUNDLE_RANGE_BYTES: usize = 256 * 1024 * 1024;
/// 单个 Unity 对象的读取上限。
pub(crate) const MAX_UNITY_OBJECT_BYTES: usize = 256 * 1024 * 1024;
/// SerializedFile 元数据前缀上限；它包含类型树和对象目录，不包含对象数据。
pub(crate) const MAX_SERIALIZED_METADATA_BYTES: usize = 32 * 1024 * 1024;
const MAX_CONVERSION_UNPACKED_SIZE: usize = 1024 * 1024 * 1024;
#[path = "asset_bundle/block_cache.rs"]
mod block_cache;
pub(crate) use block_cache::BundleBlockCache;
#[path = "asset_bundle/ranges.rs"]
mod ranges;
#[allow(unused_imports)] // The standalone CLI only uses the whole-node compatibility entry.
pub(crate) use ranges::{read_bundle_file_range, read_bundle_file_ranges};
#[path = "asset_bundle/level_metadata.rs"]
mod level_metadata;
#[allow(unused_imports)] // App entry points are unused when the CLI includes this module.
pub(crate) use level_metadata::{
    read_level_set_metadata_input, read_serialized_metadata, read_serialized_object,
};
#[path = "asset_bundle/recompress.rs"]
#[cfg(feature = "bundle-recompression")]
pub(crate) mod recompress;

/// 解析出来的关卡集元数据。
///
/// 可序列化是为了**磁盘缓存**：解析一份 info 在 debug 构建下要几秒，而内容
/// 只在安装/替换关卡集时变。缓存键是文件内容的 SHA-256，与路径和 mtime 无关，
/// 所以重命名、复制、重装到别的目录都能复用同一份结果。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LevelSetMetadata {
    pub name: String,
    pub name_zh: Option<String>,
    pub author: String,
    pub version: String,
    /// 关卡集 uid（由 `baseUID + version` 的 MD5 得到）。
    ///
    /// 注意它**随版本变化**，不能当「同一个地图集」的稳定标识：做升级检测
    /// 要用 `name + author`，或在有 `base_uid` 时优先用它。
    pub uid: String,
    /// 作者的稳定标识（不随版本变化）。老导出可能没有。
    pub base_uid: Option<String>,
    pub levels: Vec<LevelMetadata>,
}

/// 单个关卡的元数据。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LevelMetadata {
    pub name: String,
    pub name_zh: Option<String>,
    pub scene_name: String,
    pub min_order_count: i32,
    pub max_order_count: i32,
}

/// 解析失败的原因。
///
/// 区分「不是 AssetBundle」「是但结构不认识」「找不到关卡集对象」，因为
/// 三者的处理方式不同：第一种说明文件损坏，第二种说明遇到未支持的 Unity
/// 版本，第三种说明资源导出不完整。扫描时都不应中断整个列表。
#[derive(Debug)]
pub enum ParseError {
    /// 魔数不对，不是 UnityFS 文件。
    NotABundle,
    /// 容器或 SerializedFile 解析失败（截断、压缩损坏、版本不支持）。
    Corrupt(String),
    /// 没找到关卡集信息对象（`LevelSetInfoSO`）。
    MissingLevelSetInfo,
    /// IO 错误。
    Io(std::io::Error),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        /*
         * 返回 tag，由前端翻译。
         *
         * 技术细节必须走 `?reason=` 查询串，不能像以前那样拼成
         * `assetBundle.corrupt:<细节>`：前端只认查询串形态，冒号后面那串会被
         * 当成 tag 的一部分去查表，查不到就把整串原样显示给用户
         * （实测界面里出现过 `assetBundle.corrupt:lzma: lzma data error`）。
         */
        match self {
            Self::NotABundle => write!(f, "assetBundle.notABundle"),
            Self::Corrupt(reason) => write!(
                f,
                "{}",
                crate::locale_tag::with_params("assetBundle.corrupt", &[("reason", reason)])
            ),
            Self::MissingLevelSetInfo => write!(f, "assetBundle.missingLevelSetInfo"),
            Self::Io(error) => write!(
                f,
                "{}",
                crate::locale_tag::with_params(
                    "assetBundle.ioFailed",
                    &[("reason", &error.to_string())]
                )
            ),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<std::io::Error> for ParseError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// 从 info 文件的完整字节里解析关卡集元数据。
#[cfg(test)]
pub fn parse_level_set(bytes: &[u8]) -> Result<LevelSetMetadata, ParseError> {
    if !unityfs::is_unity_bundle(bytes) {
        return Err(ParseError::NotABundle);
    }
    /*
     * 自己解 UnityFS 容器，再把每个内部文件交给 `unityfs` 的 SerializedFile。
     *
     * 为什么不直接用 `unityfs::Bundle`：它的数据块解压只处理 LZ4（`2 | 3`），
     * 遇到 LZMA（`1`）会把**压缩数据当原始数据**直接拼进去，于是内部文件的
     * offset/size 校验全部失败、`files` 返回空。而 DIYLevel 的 info 恰恰是用
     * LZMA 压缩数据块（块 flags = 0x41）。
     *
     * 容器格式本身简单（头部 + 块表 + 两段解压），自己解更可靠；
     * 真正复杂的是 SerializedFile 与类型树，那部分交给 crate。
     */
    parse_level_set_entries(read_bundle_metadata_entries(bytes)?)
}

pub(crate) fn parse_level_set_reader(
    reader: impl Read + Seek,
    length: usize,
) -> Result<LevelSetMetadata, ParseError> {
    level_metadata::read_metadata_input(reader, length)?.parse()
}

#[cfg(test)]
fn parse_level_set_entries(
    entries: Vec<(String, Vec<u8>)>,
) -> Result<LevelSetMetadata, ParseError> {
    metadata_documents(entries)
        .find_map(|(_, file)| collect_level_set(&file))
        .ok_or(ParseError::MissingLevelSetInfo)
}

pub(crate) fn metadata_documents(
    entries: Vec<(String, Vec<u8>)>,
) -> impl Iterator<Item = (String, SerializedFile)> {
    entries.into_iter().filter_map(|(name, data)| {
        if data.len() < 20 || !matches!(u32::from_be_bytes(data[8..12].try_into().unwrap()), 9..=30)
        {
            return None;
        }
        let mut reader = Reader::new(data, unityfs::UnityVersion::default());
        try_read_serialized(&mut reader).map(|file| (name, file))
    })
}

/// 尝试把一段字节当成 SerializedFile 读；失败返回 `None`。
///
/// `unityfs` 遇到不认识的布局时可能 panic（内部有 `unwrap`），而扫描一个坏
/// 文件不该让整个地图列表崩掉，所以这里捕获 panic。
pub(crate) fn try_read_serialized(reader: &mut Reader) -> Option<SerializedFile> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        SerializedFile::read(reader)
    }))
    .ok()
}

/// 地图目录扫描和预览目录只解析小型关卡集、关卡与配置对象。
pub(crate) const MAX_METADATA_OBJECT_BYTES: usize = 4 * 1024 * 1024;

/// 兼容旧整块入口时允许一次展开的节点大小。
///
/// 正常扫描和预览不走这个入口；它只保留给转换和旧格式回退，避免旧路径无界分配。
const MAX_WHOLE_NODE_READ_BYTES: usize = MAX_BUNDLE_RANGE_BYTES;
pub(crate) const MAX_MAP_METADATA_INPUT_BYTES: usize = 512 * 1024 * 1024;

fn checked_node_range(
    node_start: usize,
    node_size: usize,
    offset: usize,
    size: usize,
    total: usize,
) -> Result<(usize, usize), ParseError> {
    if size > MAX_BUNDLE_RANGE_BYTES {
        return Err(ParseError::Corrupt("range too large".into()));
    }
    if offset.checked_add(size).is_none_or(|end| end > node_size) {
        return Err(ParseError::Corrupt("node range".into()));
    }
    let start = node_start
        .checked_add(offset)
        .ok_or_else(|| ParseError::Corrupt("node range".into()))?;
    let end = start
        .checked_add(size)
        .filter(|end| *end <= total)
        .ok_or_else(|| ParseError::Corrupt("node range".into()))?;
    Ok((start, end))
}

// Filter by type tree before fetching or decoding data such as inline textures.
pub(crate) fn is_level_metadata_object(object: &ObjectReader) -> bool {
    object.byte_size <= MAX_METADATA_OBJECT_BYTES
        && object.serialized_type.as_ref().is_some_and(|serialized| {
            serialized
                .nodes
                .iter()
                .any(|node| matches!(node.m_Name.as_str(), "levelSetName" | "levelName"))
        })
}

pub(crate) fn collect_level_set(file: &SerializedFile) -> Option<LevelSetMetadata> {
    /*
     * 对象数据是**小端**，而 `Reader::new` 默认大端。Reader 在循环外建一次：
     * `read_typetree` 内部会定位到对象自己的区间，不会消费外层游标。
     */
    let mut object_reader = Reader {
        data: file.data.clone(),
        pos: 0,
        endian: file.endian,
        unity_version: file.unity_version.clone(),
    };
    collect_level_set_values(
        file.objects
            .iter()
            .filter(|object| is_level_metadata_object(object))
            .filter_map(|object| {
                object
                    .read_typetree(&mut object_reader, &file.ref_types)
                    .ok()
                    .map(|value| (object.path_id, value))
            }),
    )
}

fn collect_level_set_values(
    objects: impl IntoIterator<Item = (i64, UnityValue)>,
) -> Option<LevelSetMetadata> {
    let mut set_object = None;
    let mut level_objects: Vec<(i64, LevelMetadata)> = Vec::new();

    for (path_id, value) in objects {
        let UnityValue::Map(map) = value else {
            continue;
        };
        if map.contains_key("levelSetName") {
            set_object = Some(map);
        } else if map.contains_key("levelName") {
            level_objects.push((
                path_id,
                LevelMetadata {
                    name: string_of(&map, "levelName"),
                    name_zh: non_empty(string_of(&map, "levelNameZH")),
                    scene_name: string_of(&map, "sceneName"),
                    min_order_count: int_of(&map, "minOrderCount"),
                    max_order_count: int_of(&map, "maxOrderCount"),
                },
            ));
        }
    }

    let set = set_object?;
    /*
     * 按 `levelInfos` 的声明过滤并排序。对象表顺序不保证与声明一致，
     * 而老导出可能没有声明，所以声明为空时保留对象表中的全部关卡。
     */
    let declared: Vec<i64> = match set.get("levelInfos") {
        Some(UnityValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                UnityValue::PPtr { path_id, .. } => Some(*path_id),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if !declared.is_empty() {
        level_objects.retain(|(path_id, _)| declared.contains(path_id));
        level_objects.sort_by_key(|(path_id, _)| {
            declared
                .iter()
                .position(|want| want == path_id)
                .unwrap_or(usize::MAX)
        });
    }
    let levels = level_objects.into_iter().map(|(_, level)| level).collect();

    Some(LevelSetMetadata {
        name: string_of(&set, "levelSetName"),
        name_zh: non_empty(string_of(&set, "levelSetNameZH")),
        author: string_of(&set, "author"),
        version: string_of(&set, "version"),
        uid: string_of(&set, "uid"),
        base_uid: non_empty(string_of(&set, "baseUID")),
        levels,
    })
}

/// 从 UnityValue 映射里取字符串字段，缺失时返回空串。
pub(crate) fn string_of(map: &std::collections::BTreeMap<String, UnityValue>, key: &str) -> String {
    match map.get(key) {
        Some(UnityValue::String(value)) => value.clone(),
        _ => String::new(),
    }
}

/// 从 UnityValue 映射里取整数字段，缺失时返回 0。
pub(crate) fn int_of(map: &std::collections::BTreeMap<String, UnityValue>, key: &str) -> i32 {
    match map.get(key) {
        Some(UnityValue::Int32(value)) => *value,
        Some(UnityValue::Int64(value)) => *value as i32,
        Some(UnityValue::UInt32(value)) => *value as i32,
        _ => 0,
    }
}

/// 把空字符串转成 `None`，避免上层到处判空。
fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
#[path = "asset_bundle/tests.rs"]
mod tests;
// ===== UnityFS 容器解析 =====
//
// 这部分自己实现而不依赖 `unityfs::Bundle`：后者的数据块解压缺 LZMA 分支
// （详见 `parse_level_set` 的说明）。容器格式本身不长，验证成本可控。

/// 压缩方式（AssetBundle 的块 flags 低 6 位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compression {
    None,
    Lzma,
    Lz4,
    Lz4HighCompression,
}

impl Compression {
    fn from_flags(flags: u32) -> Result<Self, ParseError> {
        match flags & 0x3f {
            0 => Ok(Self::None),
            1 => Ok(Self::Lzma),
            2 => Ok(Self::Lz4),
            3 => Ok(Self::Lz4HighCompression),
            other => Err(ParseError::Corrupt(format!("compression={other}"))),
        }
    }
}

/// 按压缩方式解开一段数据。
fn decompress(
    data: &[u8],
    uncompressed_size: usize,
    compression: Compression,
) -> Result<Vec<u8>, ParseError> {
    if uncompressed_size > 512 * 1024 * 1024 {
        return Err(ParseError::Corrupt("block too large".into()));
    }
    match compression {
        Compression::None => {
            if data.len() < uncompressed_size {
                return Err(ParseError::Corrupt("block truncated".into()));
            }
            Ok(data[..uncompressed_size].to_vec())
        }
        Compression::Lz4 | Compression::Lz4HighCompression => {
            // LZ4HC 与 LZ4 的**解压**完全相同，只是压缩率/速度不同，
            // 所以两种 flags 走同一条路径。
            let mut out = vec![0u8; uncompressed_size];
            let written = lz4_flex::block::decompress_into(data, &mut out)
                .map_err(|error| ParseError::Corrupt(format!("lz4: {error}")))?;
            out.truncate(written);
            Ok(out)
        }
        Compression::Lzma => decompress_lzma_block(data, uncompressed_size),
    }
}

#[cfg(feature = "bundle-recompression")]
fn decompress_lzma_block(data: &[u8], uncompressed_size: usize) -> Result<Vec<u8>, ParseError> {
    let mut decoded = recompress::lzma_reader(data, data.len())?;
    let mut output = vec![0; uncompressed_size];
    decoded
        .read_exact(&mut output)
        .map_err(recompress::lzma_error)?;
    if decoded.read(&mut [0]).map_err(recompress::lzma_error)? != 0 {
        return Err(ParseError::Corrupt("block size".into()));
    }
    Ok(output)
}

// The standalone CLI's no-default build provides a one-shot Rust decoder.
#[cfg(not(feature = "bundle-recompression"))]
fn decompress_lzma_block(data: &[u8], uncompressed_size: usize) -> Result<Vec<u8>, ParseError> {
    if data.len() < 5 {
        return Err(ParseError::Corrupt("lzma properties truncated".into()));
    }
    let mut standard = Vec::with_capacity(data.len() + 8);
    standard.extend_from_slice(&data[..5]);
    /*
     * 长度字段写 `u64::MAX`（= alone 头里的「未知长度」）而不是真实解压大小。
     *
     * Unity 既然省掉了这 8 字节，流里就带 EOS marker。liblzma 的 alone 解码器
     * 看到「已知长度」就会按那个长度停，与 EOS 位置对不上时直接报 `data error`
     * （实测 test_level / oc1_story 都栽在这里）；声明未知长度后它按 EOS 结束，
     * 解出来的长度再由下面那句校验兜底。
     */
    standard.extend_from_slice(&u64::MAX.to_le_bytes());
    standard.extend_from_slice(&data[5..]);

    let mut stream = xz2::stream::Stream::new_lzma_decoder(u64::MAX)
        .map_err(|error| ParseError::Corrupt(format!("lzma: {error}")))?;
    let mut out = Vec::with_capacity(uncompressed_size);
    stream
        .process_vec(&standard, &mut out, xz2::stream::Action::Finish)
        .map_err(|error| ParseError::Corrupt(format!("lzma: {error}")))?;
    if out.len() != uncompressed_size {
        return Err(ParseError::Corrupt(format!(
            "lzma size {} != {uncompressed_size}",
            out.len()
        )));
    }
    Ok(out)
}

/// 大端读取辅助（AssetBundle 头与 blocksInfo 固定大端）。
struct BundleReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> BundleReader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], ParseError> {
        if self
            .pos
            .checked_add(count)
            .is_none_or(|end| end > self.bytes.len())
        {
            return Err(ParseError::Corrupt("bundle truncated".into()));
        }
        let slice = &self.bytes[self.pos..self.pos + count];
        self.pos += count;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, ParseError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32, ParseError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn i64(&mut self) -> Result<i64, ParseError> {
        Ok(i64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn cstr(&mut self) -> Result<String, ParseError> {
        let end = self
            .bytes
            .get(self.pos..)
            .ok_or_else(|| ParseError::Corrupt("cstring truncated".into()))?
            .iter()
            .position(|byte| *byte == 0)
            .map(|offset| self.pos + offset)
            .ok_or_else(|| ParseError::Corrupt("cstring unterminated".into()))?;
        let text = String::from_utf8_lossy(&self.bytes[self.pos..end]).into_owned();
        self.pos = end + 1;
        Ok(text)
    }
}

/// 保留内部文件边界，预览中的外部对象和流式纹理按目录定位。
pub(crate) struct BundleLayout {
    pub directory: Vec<(String, usize, usize)>,
    #[cfg(feature = "bundle-recompression")]
    directory_digest: [u8; 32],
    data_start: usize,
    total: usize,
    blocks: Vec<(usize, usize, u16)>,
}
fn bundle_layout_with_limit(
    length: usize,
    max_total: usize,
    read: impl FnMut(usize, usize) -> Result<Vec<u8>, ParseError>,
) -> Result<BundleLayout, ParseError> {
    Ok(parse_bundle_layout(length, max_total, read)?.layout)
}

pub(crate) const BUNDLE_PREFIX_SIZE: usize = 4096;

struct BundleHeader {
    #[cfg(feature = "bundle-recompression")]
    version: u32,
    flags: u32,
    #[cfg(feature = "bundle-recompression")]
    size_offset: usize,
    info_start: usize,
    compressed_info_size: usize,
    uncompressed_info_size: usize,
    data_start: usize,
}

struct ParsedBundleLayout {
    layout: BundleLayout,
    #[cfg(feature = "bundle-recompression")]
    header: BundleHeader,
    #[cfg(feature = "bundle-recompression")]
    info: Vec<u8>,
    #[cfg(feature = "bundle-recompression")]
    directory_start: usize,
}

#[cfg(feature = "bundle-recompression")]
fn bundle_conversion_layout(
    length: usize,
    read: impl FnMut(usize, usize) -> Result<Vec<u8>, ParseError>,
) -> Result<(BundleLayout, BundleHeader, Vec<u8>, usize), ParseError> {
    let parsed = parse_bundle_layout(length, usize::MAX, read)?;
    Ok((
        parsed.layout,
        parsed.header,
        parsed.info,
        parsed.directory_start,
    ))
}

fn read_bundle_header(prefix: &[u8], length: usize) -> Result<BundleHeader, ParseError> {
    if !prefix.starts_with(b"UnityFS\0") {
        return Err(ParseError::NotABundle);
    }
    let mut reader = BundleReader {
        bytes: prefix,
        pos: 8,
    };
    let version = reader.u32()?;
    let _ = reader.cstr()?;
    let _ = reader.cstr()?;
    #[cfg(feature = "bundle-recompression")]
    let size_offset = reader.pos;
    if usize::try_from(reader.i64()?).ok() != Some(length) {
        return Err(ParseError::Corrupt("bundle size".into()));
    }
    let compressed_info_size = reader.u32()? as usize;
    let uncompressed_info_size = reader.u32()? as usize;
    if compressed_info_size > 16 * 1024 * 1024 || uncompressed_info_size > 64 * 1024 * 1024 {
        return Err(ParseError::Corrupt("info too large".into()));
    }
    let flags = reader.u32()?;
    if version >= 7 {
        reader.pos = (reader.pos + 15) & !15;
    }
    let header_end = reader.pos;
    let info_start = if flags & 0x80 != 0 {
        length
            .checked_sub(compressed_info_size)
            .ok_or_else(|| ParseError::Corrupt("info offset".into()))?
    } else {
        header_end
    };
    let mut data_start = if flags & 0x80 != 0 {
        header_end
    } else {
        info_start + compressed_info_size
    };
    if flags & 0x200 != 0 {
        data_start = (data_start + 15) & !15;
    }
    Ok(BundleHeader {
        #[cfg(feature = "bundle-recompression")]
        version,
        flags,
        #[cfg(feature = "bundle-recompression")]
        size_offset,
        info_start,
        compressed_info_size,
        uncompressed_info_size,
        data_start,
    })
}

fn parse_bundle_layout(
    length: usize,
    max_total: usize,
    mut read: impl FnMut(usize, usize) -> Result<Vec<u8>, ParseError>,
) -> Result<ParsedBundleLayout, ParseError> {
    let prefix = read(0, length.min(BUNDLE_PREFIX_SIZE))?;
    let header = read_bundle_header(&prefix, length)?;
    let data_end = if header.flags & 0x80 != 0 {
        header.info_start
    } else {
        length
    };
    if header.data_start > data_end {
        return Err(ParseError::Corrupt("block range".into()));
    }
    let info = decompress(
        &read(header.info_start, header.compressed_info_size)?,
        header.uncompressed_info_size,
        Compression::from_flags(header.flags)?,
    )?;
    let mut ir = BundleReader {
        bytes: &info,
        pos: 16,
    };
    let count = ir.u32()? as usize;
    if count > info.len() / 10 {
        return Err(ParseError::Corrupt("block count".into()));
    }
    let mut blocks = Vec::with_capacity(count);
    let mut total = 0usize;
    let mut packed = header.data_start;
    for _ in 0..count {
        let size = ir.u32()? as usize;
        let compressed = ir.u32()? as usize;
        let flags = ir.u16()?;
        packed = packed
            .checked_add(compressed)
            .filter(|&end| end <= data_end)
            .ok_or_else(|| ParseError::Corrupt("block range".into()))?;
        total = total
            .checked_add(size)
            .filter(|n| *n <= max_total)
            .ok_or_else(|| ParseError::Corrupt("bundle too large".into()))?;
        blocks.push((size, compressed, flags));
    }
    #[cfg(feature = "bundle-recompression")]
    let directory_start = ir.pos;
    let nodes = ir.u32()? as usize;
    if nodes > info.len() / 21 {
        return Err(ParseError::Corrupt("node count".into()));
    }
    let mut directory = Vec::new();
    for _ in 0..nodes {
        let bad_range = || ParseError::Corrupt("node range".into());
        let offset = usize::try_from(ir.i64()?).map_err(|_| bad_range())?;
        let size = usize::try_from(ir.i64()?).map_err(|_| bad_range())?;
        let _flags = ir.u32()?;
        let name = ir.cstr()?;
        if offset.checked_add(size).is_none_or(|end| end > total) {
            return Err(bad_range());
        }
        directory.push((name, offset, size));
    }
    if directory
        .iter()
        .try_fold(0usize, |total, (_, _, size)| total.checked_add(*size))
        .is_none_or(|n| n > max_total)
    {
        return Err(ParseError::Corrupt("directory too large".into()));
    }
    Ok(ParsedBundleLayout {
        layout: BundleLayout {
            directory,
            #[cfg(feature = "bundle-recompression")]
            directory_digest: {
                use sha2::{Digest, Sha256};
                Sha256::digest(&info[directory_start..]).into()
            },
            data_start: header.data_start,
            total,
            blocks,
        },
        #[cfg(feature = "bundle-recompression")]
        header,
        #[cfg(feature = "bundle-recompression")]
        info,
        #[cfg(feature = "bundle-recompression")]
        directory_start,
    })
}
#[cfg(test)]
fn bundle_layout(bytes: &[u8]) -> Result<BundleLayout, ParseError> {
    bundle_layout_with_limit(bytes.len(), 512 * 1024 * 1024, |start, size| {
        let end = start
            .checked_add(size)
            .ok_or_else(|| ParseError::Corrupt("range overflow".into()))?;
        bytes
            .get(start..end)
            .map(|b| b.to_vec())
            .ok_or_else(|| ParseError::Corrupt("bundle truncated".into()))
    })
}
/// Inspect compression without reading scene payloads; the queue skips LZ4 before allocating it.
#[allow(dead_code)] // Shared with the read-only metadata CLI.
pub(crate) fn bundle_needs_conversion(path: &std::path::Path) -> Result<bool, ParseError> {
    let mut file = std::fs::File::open(path)?;
    let length = usize::try_from(file.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    let layout = ranges::read_layout(&mut file, length)?;
    Ok(layout.blocks.iter().any(|block| block.2 & 63 == 1))
}
/// Seek only to header and directory: indexing installed game bundles never reads
/// their scene/texture payloads. The metadata-only CLI does not use this entry.
#[allow(dead_code)]
pub(crate) fn bundle_file_names(path: &std::path::Path) -> Result<Vec<String>, ParseError> {
    let mut file = std::fs::File::open(path)?;
    let length = usize::try_from(file.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    let layout = ranges::read_layout(&mut file, length)?;
    Ok(layout
        .directory
        .into_iter()
        .map(|(name, _, _)| name)
        .collect())
}
/// Expand every bundle entry for fixture comparisons.
#[cfg(test)]
pub(crate) fn read_bundle_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ParseError> {
    let BundleLayout {
        directory,
        data_start,
        total,
        blocks,
        ..
    } = bundle_layout(bytes)?;
    let mut reader = BundleReader {
        bytes,
        pos: data_start,
    };
    let mut data = Vec::with_capacity(total);
    for (size, compressed, flags) in blocks {
        let block = decompress(
            reader.take(compressed)?,
            size,
            Compression::from_flags(flags as u32)?,
        )?;
        if block.len() != size {
            return Err(ParseError::Corrupt("block size".into()));
        }
        data.extend(block);
    }
    directory
        .into_iter()
        .map(|(name, offset, size)| {
            let end = offset
                .checked_add(size)
                .ok_or_else(|| ParseError::Corrupt("node overflow".into()))?;
            let bytes = data
                .get(offset..end)
                .ok_or_else(|| ParseError::Corrupt("node bounds".into()))?;
            Ok((name, bytes.to_vec()))
        })
        .collect()
}

/// Read serialized CAB nodes without expanding their external resource streams.
#[cfg(test)]
pub(crate) fn read_bundle_metadata_entries(
    bytes: &[u8],
) -> Result<Vec<(String, Vec<u8>)>, ParseError> {
    read_metadata_entries(std::io::Cursor::new(bytes), bytes.len())
}

pub(crate) fn read_bundle_metadata_file(
    path: &std::path::Path,
) -> Result<Vec<(String, Vec<u8>)>, ParseError> {
    let file = std::fs::File::open(path)?;
    let length = usize::try_from(file.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    read_metadata_entries(file, length)
}

fn read_metadata_entries(
    mut source: impl Read + Seek,
    length: usize,
) -> Result<Vec<(String, Vec<u8>)>, ParseError> {
    let layout = ranges::read_layout(&mut source, length)?;
    let nodes: Vec<_> = layout
        .directory
        .iter()
        .filter(|(name, _, _)| !is_external_resource_node(name))
        .collect();
    // Check all sizes before the compatibility path allocates any whole CABs.
    let mut retained = 0usize;
    for (_, _, size) in &nodes {
        if *size > MAX_WHOLE_NODE_READ_BYTES {
            return Err(ParseError::Corrupt("range too large".into()));
        }
        retained = retained
            .checked_add(*size)
            .filter(|&n| n <= MAX_MAP_METADATA_INPUT_BYTES)
            .ok_or_else(|| ParseError::Corrupt("bundle too large".into()))?;
    }
    nodes
        .into_iter()
        .map(|node| {
            let data =
                ranges::read_ranges(&mut source, &layout, node, &[(0, None)], None)?.remove(0);
            Ok((node.0.clone(), data))
        })
        .collect()
}

pub(crate) fn is_external_resource_node(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("resS") || extension.eq_ignore_ascii_case("resource")
    })
}

#[cfg(test)]
#[path = "asset_bundle/rw_fixture_tests.rs"]
mod rw_fixture_tests;
