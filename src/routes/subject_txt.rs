use worker::*;

use crate::{
    repositories::bbs_repository::{BbsRepository, ThreadStatus},
    thread::Ch5ThreadFormatter,
    utils::response_shift_jis_text_plain_with_cache,
};

pub async fn route_subject_txt(repo: &BbsRepository<'_>, board_id: usize) -> Result<Response> {
    let Ok(mut threads) = repo.get_threads(board_id, ThreadStatus::Unarchived).await else {
        return Response::error("internal server error", 500);
    };

    threads.sort_by_key(|x| u64::max_value() - x.last_modified.parse::<u64>().unwrap());

    let threads_body = threads.format_threads();
    response_shift_jis_text_plain_with_cache(&threads_body, 5)
}

pub async fn route_kako_subject_txt(
    env: &Env,
    repo: &BbsRepository<'_>,
    board_id: usize,
    board_key: &str,
) -> Result<Response> {
    let Ok(threads) = crate::kako::list_kako_threads(env, repo, board_id, board_key).await else {
        return Response::error("internal server error", 500);
    };

    let threads_body = threads.format_threads();
    response_shift_jis_text_plain_with_cache(&threads_body, 60)
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub async fn route_kako_index(
    env: &Env,
    repo: &BbsRepository<'_>,
    board_id: usize,
    board_key: &str,
    board_title: &str,
) -> Result<Response> {
    let Ok(threads) = crate::kako::list_kako_threads(env, repo, board_id, board_key).await else {
        return Response::error("internal server error", 500);
    };

    let mut items = String::new();
    for th in &threads {
        let id = escape_html(&th.thread_number);
        let title = escape_html(&th.title.replace('\n', ""));
        let op = th
            .op_author_id
            .as_deref()
            .map(|x| format!(" [{}★]", escape_html(x)))
            .unwrap_or_default();
        items.push_str(&format!(
            "<li><a href=\"/{bk}/kako/{a}/{b}/{id}.dat\">{title}{op}</a> ({n})</li>\n",
            bk = escape_html(board_key),
            a = &id[..id.len().min(4)],
            b = &id[..id.len().min(5)],
            n = th.response_count,
        ));
    }

    let html = format!(
        "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>{t} 過去ログ</title></head><body>\
<h1>{t} 過去ログ</h1><p><a href=\"/{bk}/\">掲示板に戻る</a> / \
<a href=\"/{bk}/kako/subject.txt\">subject.txt</a></p><ul>\n{items}</ul>\
{empty}</body></html>",
        t = escape_html(board_title),
        bk = escape_html(board_key),
        empty = if threads.is_empty() { "<p>過去ログはまだありません。</p>" } else { "" },
    );
    Response::from_html(html).map(|mut x| {
        let _ = x.headers_mut().append("Cache-Control", "s-maxage=60");
        x
    })
}
