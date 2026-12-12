//! 纯 Rust 的 `xz2` 兼容层 —— **只为本 crate 复用 `asset_bundle.rs` 而存在**。
//!
//! ## 为什么需要它
//!
//! `src-tauri/src/asset_bundle.rs` 解 Unity 的 LZMA 数据块时用的是 `xz2`，
//! 而 `xz2` 背后是 `lzma-sys`：它在构建期用 cc 把 liblzma 的 C 源码编成静态库。
//! 一个「读 4 个字段」的小工具为此要求用户装 C 工具链、并在 Windows 上撞
//! cc-rs 的归档 bug（对象文件路径超过 4000 字符会分批，MSVC 的 `lib.exe`
//! 第二批把正在写的 .a 当输入打开，直接 LNK1104）—— 代价远大于收益。
//!
//! 于是本 crate **不依赖 crates.io 的 `xz2`**，而是在 crate 根放一个同名模块
//! 提供它用到的那两个 API。`asset_bundle.rs` 里的 `xz2::stream::...` 因此解析
//! 到这里，一行都不用改。
//!
//! ## 用 lzma-rs 解码的代价与依据
//!
//! `lzma-rs` 是纯 Rust 实现，实测比 C 版 liblzma 慢约 3 倍（`asset_bundle.rs`
//! 的注释里有实测：131 MB 真实地图 debug 构建 13584 ms vs 4557 ms）。对一个
//! 只读单份 info 的命令行工具，这个差距可以接受；而**功能性已经被应用侧验证过**
//! —— 那次基准就是先用 `lzma-rs` 跑通全部真实地图后才换的 C 版。
//!
//! 唯一的语义差异在「未知长度」的处理上：`lzma-rs` 同样把 alone 头里的
//! `0xFFFF_FFFF_FFFF_FFFF` 当作「解到 EOS 为止」，与 liblzma 一致，
//! 所以 `asset_bundle.rs` 补的那个 13 字节头原样可用。

pub mod stream {
    use std::io::Cursor;

    /// 与 `xz2::stream::Action` 同名同义；纯 Rust 解码是一次性的，用不到它。
    #[derive(Debug, Clone, Copy)]
    pub enum Action {
        Run,
        Finish,
    }

    /// 与 `xz2::stream::Status` 对应；调用方只关心 `Result` 的成败。
    #[derive(Debug)]
    pub struct Status;

    /// 解码错误。只用于 `ParseError::Corrupt` 的 reason 字段，不需要分类。
    #[derive(Debug)]
    pub struct Error(String);

    impl std::fmt::Display for Error {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(&self.0)
        }
    }

    impl std::error::Error for Error {}

    /// 与 `xz2::stream::Stream` 对应的最小壳子。
    pub struct Stream;

    impl Stream {
        /// `unpacked_size` 参数与 xz2 同义：传 `u64::MAX` 表示「长度未知，读到 EOS」。
        ///
        /// 这里不校验也不使用它 —— `lzma-rs` 直接按 alone 头里的长度字段做判断，
        /// 而调用方传的正是头里那个值。
        pub fn new_lzma_decoder(_unpacked_size: u64) -> Result<Self, Error> {
            Ok(Self)
        }

        /// 把 `input` 整个当作一份 `.lzma`（alone）流转成 `output`。
        ///
        /// 与 xz2 的 `process_vec` 一样是**追加**写入，调用方负责事后核对长度。
        pub fn process_vec(
            &mut self,
            input: &[u8],
            output: &mut Vec<u8>,
            _action: Action,
        ) -> Result<Status, Error> {
            let mut reader = Cursor::new(input);
            lzma_rs::lzma_decompress(&mut reader, output)
                .map_err(|error| Error(error.to_string()))?;
            Ok(Status)
        }
    }
}
