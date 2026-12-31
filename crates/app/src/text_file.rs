use crate::{
    runtime::Job,
    settings::{Outcome, TextLimit},
};
use std::{
    fs::File,
    io::{ErrorKind, Read},
};

pub(super) fn read(mut file: File, limit: TextLimit, job: &Job) -> Outcome<String> {
    const BOM: &[u8] = b"\xef\xbb\xbf";
    const READ_ERROR: &str = "无法读取文本文件，请检查文件及读取权限";
    const FORMAT_ERROR: &str = "请拖入 UTF-8 编码的纯文本文件";
    const MEMORY_ERROR: &str = "内存不足，无法导入文本文件";

    job.check()?;
    let metadata = file.metadata().map_err(|_| READ_ERROR)?;
    if !metadata.is_file() {
        return Err("只能拖入普通文本文件");
    }

    let mut body = Vec::new();
    Read::by_ref(&mut file)
        .take(BOM.len() as u64)
        .read_to_end(&mut body)
        .map_err(|_| READ_ERROR)?;
    let mut expected = metadata.len() as usize;
    if body.starts_with(BOM) {
        body.clear();
        expected = expected.saturating_sub(BOM.len());
    }
    limit.check(expected)?;
    body.try_reserve_exact(expected.saturating_sub(body.len()))
        .map_err(|_| MEMORY_ERROR)?;

    // The file can grow after metadata was read. Read at most one byte
    // past the configured text limit so the change is caught as well.
    let mut remaining = file.take((limit.bytes() + 1 - body.len()) as u64);
    let mut buffer = [0; 64 * 1024];
    loop {
        job.check()?;
        let count = match remaining.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(READ_ERROR),
        };
        limit.check(body.len() + count)?;
        body.try_reserve(count).map_err(|_| MEMORY_ERROR)?;
        body.extend_from_slice(&buffer[..count]);
        job.update(body.len().min(expected), expected);
    }
    if body.contains(&0) {
        return Err(FORMAT_ERROR);
    }
    let text = String::from_utf8(body).map_err(|_| FORMAT_ERROR)?;
    job.check()?;
    Ok(text)
}
