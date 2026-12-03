//! 历史文件按提交顺序写入。读历史、恢复及退出要能等待已经受理的写入。

use super::{HistoryPolicy, HistorySource};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::SystemTime;

type Backlog = Arc<(Mutex<HashMap<PathBuf, usize>>, Condvar)>;
type Completion = futures::channel::oneshot::Sender<io::Result<()>>;

struct Write {
    path: PathBuf,
    bytes: Vec<u8>,
    source: HistorySource,
    policy: HistoryPolicy,
    now: SystemTime,
    complete: Completion,
    #[cfg(test)]
    config: PathBuf,
}

struct Writer {
    sender: mpsc::SyncSender<Write>,
    backlog: Backlog,
}

static WRITER: OnceLock<io::Result<Writer>> = OnceLock::new();

fn finish(backlog: &Backlog, path: &Path) {
    let (pending, wake) = backlog.as_ref();
    let mut pending = pending.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(count) = pending.get_mut(path) {
        *count -= 1;
        if *count == 0 {
            pending.remove(path);
            wake.notify_all();
        }
    }
}

fn start() -> io::Result<Writer> {
    // 每份正文上限 1 MiB。慢盘持续积压时让提交者等待，避免无限缓存用户正文。
    let (sender, writes) = mpsc::sync_channel::<Write>(8);
    let backlog: Backlog = Default::default();
    std::thread::Builder::new()
        .name("velora-history".into())
        .spawn({
            let backlog = backlog.clone();
            move || {
                for write in writes {
                    #[cfg(test)]
                    let _config = crate::config::override_test_config_root(write.config);
                    let result = std::panic::catch_unwind(|| {
                        super::record_snapshot(
                            &write.path,
                            &write.bytes,
                            write.source,
                            write.policy,
                            write.now,
                        )
                    })
                    .unwrap_or_else(|_| Err(io::Error::other("历史写入异常中止")));
                    if let Err(error) = &result {
                        eprintln!("记录文件历史失败 '{}': {error}", write.path.display());
                    }
                    finish(&backlog, &write.path);
                    // 关闭窗口后不再有界面接收者，磁盘写入及错误记录仍已完成。
                    drop(write.complete.send(result));
                }
            }
        })?;
    Ok(Writer { sender, backlog })
}

pub(crate) fn enqueue(
    path: &Path,
    bytes: &[u8],
    source: HistorySource,
    policy: HistoryPolicy,
) -> io::Result<futures::channel::oneshot::Receiver<io::Result<()>>> {
    let writer = WRITER
        .get_or_init(start)
        .as_ref()
        .map_err(|error| io::Error::other(error.to_string()))?;
    let (complete, receive) = futures::channel::oneshot::channel();
    let write = Write {
        path: path.into(),
        bytes: bytes.to_vec(),
        source,
        policy,
        now: SystemTime::now(),
        complete,
        #[cfg(test)]
        config: crate::config::VeloraConfigDirs::from_system()
            .map_err(io::Error::other)?
            .config_dir()
            .into(),
    };
    let (pending, _) = writer.backlog.as_ref();
    *pending
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entry(write.path.clone())
        .or_default() += 1;
    if writer.sender.send(write).is_err() {
        finish(&writer.backlog, path);
        return Err(io::Error::other("历史写入线程已停止"));
    }
    Ok(receive)
}

pub(crate) fn wait(path: Option<&Path>) {
    let Some(Ok(writer)) = WRITER.get() else {
        return;
    };
    let (pending, wake) = writer.backlog.as_ref();
    let pending = pending.lock().unwrap_or_else(|error| error.into_inner());
    drop(
        wake.wait_while(pending, |pending| match path {
            Some(path) => pending.contains_key(path),
            None => !pending.is_empty(),
        })
        .unwrap_or_else(|error| error.into_inner()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::file_history::{list_versions, read_snapshot_bytes};

    #[test]
    fn queued_history_remains_ordered_when_window_receivers_are_dropped() {
        let config = std::env::temp_dir().join(format!("velora-history-{}", uuid::Uuid::new_v4()));
        let _root = crate::config::override_test_config_root(config.clone());
        let path = config.join("字节.md");
        for bytes in [
            b"first\r\n".as_slice(),
            b"\xef\xbb\xbfsecond\r\n",
            b"last\n",
        ] {
            drop(enqueue(&path, bytes, HistorySource::Manual, Default::default()).unwrap());
        }
        let found: Vec<_> = list_versions(&path, Default::default(), SystemTime::now())
            .unwrap()
            .iter()
            .map(|version| read_snapshot_bytes(&version.path).unwrap())
            .collect();
        assert_eq!(
            found,
            [
                b"last\n".as_slice(),
                b"\xef\xbb\xbfsecond\r\n",
                b"first\r\n"
            ]
        );
        std::fs::remove_dir_all(config).unwrap();
    }
}
