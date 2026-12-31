
use serde::{Deserialize, Serialize};
use worker::*;

use crate::{
    board_config::BoardConfig,
    repositories::bbs_repository::{BbsRepository, ThreadStatus},
    response::Ch5ResponsesFormatter,
    thread::Thread,
};

pub const MOVE_BATCH: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KakoEntry {
    pub thread_number: String,
    pub title: String,
    pub response_count: u32,
    pub last_modified: String,
    #[serde(default)]
    pub op_author_id: Option<String>,
}

impl KakoEntry {
    fn from_thread(th: &Thread, response_count: u32) -> Self {
        Self {
            thread_number: th.thread_number.clone(),
            title: th.title.clone(),
            response_count,
            last_modified: th.last_modified.clone(),
            op_author_id: th.op_author_id.clone(),
        }
    }

    fn to_thread(&self, board_id: usize) -> Thread {
        Thread {
            title: self.title.clone(),
            response_count: self.response_count,
            thread_number: self.thread_number.clone(),
            last_modified: self.last_modified.clone(),
            board_id: board_id as u32,
            non_auth_thread: 0,
            archived: 1,
            active: 0,
            metadent: None,
            no_pool: 0,
            modulo: 0,
            op_author_id: self.op_author_id.clone(),
        }
    }
}

fn index_key(board_key: &str) -> String {
    format!("{board_key}/_index.json")
}

async fn read_index(env: &Env, board_key: &str) -> Vec<KakoEntry> {
    let Ok(kv) = env.kv(KV_BINDING) else {
        return Vec::new();
    };
    match kv.get(&index_key(board_key)).json::<Vec<KakoEntry>>().await {
        Ok(Some(v)) => v,
        _ => Vec::new(),
    }
}

pub async fn list_kako_threads_from_kv(env: &Env, board_id: usize, board_key: &str) -> Vec<Thread> {
    let mut threads = read_index(env, board_key)
        .await
        .into_iter()
        .map(|e| e.to_thread(board_id))
        .collect::<Vec<_>>();
    threads.sort_by_key(|x| u64::max_value() - x.last_modified.parse::<u64>().unwrap_or(0));
    threads
}

pub async fn list_kako_threads(
    env: &Env,
    repo: &BbsRepository<'_>,
    board_id: usize,
    board_key: &str,
) -> Result<Vec<Thread>> {
    let mut threads = repo
        .get_threads(board_id, ThreadStatus::Archived)
        .await
        .map_err(|e| Error::RustError(e.to_string()))?;
    for e in read_index(env, board_key).await {
        if !threads.iter().any(|t| t.thread_number == e.thread_number) {
            threads.push(e.to_thread(board_id));
        }
    }
    threads.sort_by_key(|x| u64::max_value() - x.last_modified.parse::<u64>().unwrap_or(0));
    Ok(threads)
}

fn build_dat(
    thread: &Thread,
    responses: &Vec<crate::response::Res>,
    default_name: &str,
) -> Vec<u8> {
    let body = responses.format_responses(&thread.title, default_name);
    encoding_rs::SHIFT_JIS.encode(&body).0.into_owned()
}

pub async fn move_archived_to_kv(
    env: &Env,
    repo: &BbsRepository<'_>,
    board_conf: &BoardConfig<'_>,
    limit: usize,
) -> Result<usize> {
    let kv = env
        .kv(KV_BINDING)
        .map_err(|e| Error::RustError(e.to_string()))?;

    let threads = repo
        .get_threads(board_conf.board_id, ThreadStatus::Archived)
        .await
        .map_err(|e| Error::RustError(e.to_string()))?;

    let mut saved: Vec<(Thread, KakoEntry)> = Vec::new();
    for th in threads.into_iter().take(limit) {
        let responses = repo
            .get_responses(board_conf.board_id, &th.thread_number, th.modulo as usize)
            .await
            .map_err(|e| Error::RustError(e.to_string()))?;
        if responses.is_empty() {
            continue;
        }
        let dat = build_dat(&th, &responses, &board_conf.default_name);
        kv.put_bytes(&kv_key(board_conf.board_key, &th.thread_number), &dat)
            .map_err(|e| Error::RustError(e.to_string()))?
            .execute()
            .await
            .map_err(|e| Error::RustError(e.to_string()))?;
        let entry = KakoEntry::from_thread(&th, responses.len() as u32);
        saved.push((th, entry));
    }
    if saved.is_empty() {
        return Ok(0);
    }

    let mut index = read_index(env, board_conf.board_key).await;
    for (_, e) in &saved {
        index.retain(|x| x.thread_number != e.thread_number);
        index.push(e.clone());
    }
    let index_json =
        serde_json::to_vec(&index).map_err(|e| Error::RustError(e.to_string()))?;
    kv.put_bytes(&index_key(board_conf.board_key), &index_json)
        .map_err(|e| Error::RustError(e.to_string()))?
        .execute()
        .await
        .map_err(|e| Error::RustError(e.to_string()))?;

    let mut moved = 0;
    for (th, _) in &saved {
        if repo
            .delete_thread(board_conf.board_id, &th.thread_number, th.modulo as usize)
            .await
            .is_ok()
        {
            moved += 1;
        }
    }
    Ok(moved)
}

const KV_BINDING: &str = "KAKO";

fn kv_key(board_key: &str, thread_id: &str) -> String {
    format!("{board_key}/{thread_id}.dat")
}

pub async fn get_kako_dat(
    env: &Env,
    repo: &BbsRepository<'_>,
    board_conf: &BoardConfig<'_>,
    thread_id: &str,
) -> Result<Option<Vec<u8>>> {
    let key = kv_key(board_conf.board_key, thread_id);
    let kv = env.kv(KV_BINDING).ok();

    if let Some(kv) = &kv {
        if let Some(bytes) = kv
            .get(&key)
            .bytes()
            .await
            .map_err(|e| Error::RustError(e.to_string()))?
        {
            return Ok(Some(bytes));
        }
    }

    let thread = repo
        .get_thread(board_conf.board_id, thread_id)
        .await
        .map_err(|e| Error::RustError(e.to_string()))?;
    let Some(thread) = thread else {
        return Ok(None);
    };
    if thread.archived == 0 {
        return Ok(None);
    }

    let responses = repo
        .get_responses(board_conf.board_id, thread_id, thread.modulo as usize)
        .await
        .map_err(|e| Error::RustError(e.to_string()))?;
    let sjis = build_dat(&thread, &responses, &board_conf.default_name);

    if let Some(kv) = &kv {
        if let Ok(builder) = kv.put_bytes(&key, &sjis) {
            let _ = builder.execute().await;
        }
    }

    Ok(Some(sjis))
}
