//! 画面の文言（M-036 の最小集合。A-022）。画面の文字列はここだけに置く。

use std::path::Path;

use ulide_core::CoreError;
use ulide_core::workspace::delete::DeletePlan;
use ulide_core::workspace::escape_display;
use ulide_core::workspace::name::NameReason;
use ulide_platform::ErrorKind;
use ulide_platform::ui::{TaskIcon, TaskSpec};

/// 製品名（タイトルバー・ダイアログのタイトル）。
pub const PRODUCT_NAME: &str = "Ultra Lightweight IDE";

/// ウィンドウのタイトル：「{name} — Ultra Lightweight IDE」。
pub fn title(name: &str) -> String {
    format!("{name} — {PRODUCT_NAME}")
}

/// ワークスペース未選択時のツリーの案内（00_Screen_Common §3.5）。
pub const TREE_HINT: &str = "フォルダが開かれていません（Ctrl+Shift+O）";

/// ターミナルパネルの見出し。
pub const TERMINAL_HEADING: &str = "ターミナル";

/// ターミナル未起動時の案内（A-004）。
pub const TERMINAL_HINT: &str =
    "ターミナルは起動していません。メニュー［ターミナル］→［ターミナルを開く］で起動します。";

/// 新規タブの表示名：「無題-{n}」。
pub fn untitled(n: u32) -> String {
    format!("無題-{n}")
}

/// 新規タブのツールチップ：「無題-{n}（未保存）」（単位 #4：FR-020。保存済みのタブはフルパス）。
pub fn untitled_tooltip(n: u32) -> String {
    format!("無題-{n}（未保存）")
}

/// タブが 0 個のときのエディタ領域の案内（単位 #4：FR-022、00_Screen_Common §3.5 Empty）。
pub const EMPTY_HINT: &str =
    "Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+Shift+O でフォルダを開く";

/// 読み取り専用のタブの表示名の後ろに付ける印（単位 #4：FR-010、SCR-001 §2.2 No.3）。
pub const TAB_READ_ONLY: &str = "[読み取り専用]";
/// 未保存のタブの閉じるボタンの位置に出す印（FR-008）。
pub const TAB_DIRTY_MARK: &str = "●";
/// 閉じるボタン。
pub const TAB_CLOSE_MARK: &str = "×";
/// タブバーのスクロール矢印（FR-021）。
pub const TAB_ARROW_LEFT: &str = "‹";
pub const TAB_ARROW_RIGHT: &str = "›";

/// タブの右クリックメニュー（単位 #4：FR-023、A-004）。表示は「名前(アクセスキー)」、
/// 項目の ID は 1 から（メニューバーと同じ規則：0＝取り消し）。
pub const TAB_MENU_CLOSE: (u32, &str, char) = (1, "閉じる(C)", 'C');
pub const TAB_MENU_SAVE: (u32, &str, char) = (2, "保存(S)", 'S');
pub const TAB_MENU_SAVE_AS: (u32, &str, char) = (3, "名前を付けて保存(A)", 'A');
/// パスのコピーは単位 #5 まで無効（A-004）。
pub const TAB_MENU_COPY_PATH: (u32, &str, char) = (4, "パスのコピー(P)", 'P');

/// ステータスバーのカーソル位置：「行 {l}, 列 {c}」（1 始まり。FR-013、00_Screen_Common §3.3 No.6）。
pub fn cursor_pos(line: usize, col: usize) -> String {
    format!("行 {line}, 列 {col}")
}

/// メニューバーの見出し（00_Screen_Common §3.7、SCR-001 の図。表示は「名前(アクセスキー)」）。
pub const MENU_BAR_LABELS: [&str; 5] = [
    "ファイル(F)",
    "編集(E)",
    "ワークスペース(W)",
    "表示(V)",
    "ターミナル(T)",
];

/// メニューの見出し（アクセスキーなし）。
pub const MENU_TITLES: [&str; 5] = ["ファイル", "編集", "ワークスペース", "表示", "ターミナル"];

/// メニューのアクセスキー（`MENU_TITLES` と同じ並び）。
pub const MENU_ACCESS: [char; 5] = ['F', 'E', 'W', 'V', 'T'];

/// E-901 の主文の先頭（00_Screen_Common §3.2.2）。続けて原因文 `{cause}` を付ける。
pub const E901_MAIN: &str = "内部エラーのため操作を実行できませんでした。";

/// E-901 の補足（主文との区切り「／」は TaskDialog の補足欄に当たる）。
pub const E901_SUB: &str = "IDE は動作を続けます。";

/// E-901 の全文：「{主文}{cause}／{補足}」（設計書の表記どおり）。
pub fn e901(cause: &str) -> String {
    format!("{E901_MAIN}{cause}／{E901_SUB}")
}

// ---------------------------------------------------------------------------
// 単位 #3：ファイルを開く・保存する（00_Screen_Common §3.2、research R-11）。
// どの関数もファイルの内容を受け取らない（原則 V）。

/// 通知（ステータスバー左端）の ID（probe の `notice`）。
pub const NOTICE_I002: &str = "I-002";
pub const NOTICE_I006: &str = "I-006";
pub const NOTICE_I009: &str = "I-009";

/// I-002：「「{name}」を読み込んでいます…（{percent}%）」。
pub fn i002_loading(name: &str, percent: u32) -> String {
    format!("「{name}」を読み込んでいます…（{percent}%）")
}

/// I-006：読み取り専用のタブへの編集操作（5 秒で消える）。
pub const I006_READ_ONLY: &str =
    "このタブは読み取り専用です。編集した内容を保存するには「名前を付けて保存」を使ってください。";

/// I-009：「「{name}」を保存しています…」。
pub fn i009_saving(name: &str) -> String {
    format!("「{name}」を保存しています…")
}

// ---------------------------------------------------------------------------
// 単位 #7：検索・置換（ui-findbar.md §4）。クエリ・置換語・本文は受け取らない（原則 V）。

/// 通知の ID：I-004（一致なし。probe の `notice` に出る）。
pub const NOTICE_I004: &str = "I-004";
/// 通知の ID：I-008（置換の件数）。
pub const NOTICE_I008: &str = "I-008";

/// I-004：一致が 0 件（件数表示にも使う）。
pub const I004_NO_MATCH: &str = "一致する箇所はありません";

/// I-008：「{n} 件を置換しました。」
pub fn i008_replaced(n: usize) -> String {
    format!("{n} 件を置換しました。")
}

/// 件数欄：検索中（デバウンス中・ワーカー実行中）。
pub const FIND_SEARCHING: &str = "検索中…";

/// 件数欄：一致が上限に達したときの件数部（`"{i}/100,000+"`）。
pub const FIND_TRUNCATED: &str = "100,000+";

/// 件数欄の文字列。`Empty` は何も表示しないので `None`。
pub fn count_text(label: ulide_core::search::CountLabel) -> Option<String> {
    use ulide_core::search::CountLabel as L;
    match label {
        L::Empty => None,
        L::Searching => Some(FIND_SEARCHING.to_string()),
        L::NoMatch => Some(I004_NO_MATCH.to_string()),
        L::Index { i, n } => Some(format!("{i}/{n}")),
        L::IndexTruncated { i } => Some(format!("{i}/{FIND_TRUNCATED}")),
    }
}

// ---------------------------------------------------------------------------
// 単位 #8：ワークスペース・ファイルツリー・ファイル名検索（data-model §5）。パス・検索語は E-201 の
// 表示以外に受け取らない（原則 V）。

/// 通知の ID：I-007（ワークスペースが無いときの Ctrl+P。probe の `notice`）。
pub const NOTICE_I007: &str = "I-007";
/// I-007：ステータスバー（5 秒）。
pub const I007_NO_WORKSPACE: &str = "フォルダが開かれていません。ファイル名で開くには、先にフォルダを開いてください（Ctrl+Shift+O）。";
/// I-003：ファイル名検索の候補が 0 件（候補の位置に表示）。
pub const I003_NO_FILE: &str = "該当するファイルはありません";
/// フォルダ選択ダイアログのタイトル（SCR-016）。
pub const OPEN_FOLDER_TITLE: &str = "フォルダを開く";
/// ツリー：読み取り不可のフォルダの行に付ける（FR-012、A-005）。
pub const TREE_UNREADABLE: &str = "（読み取り不可）";
/// ツリー：読み込み中のフォルダの子の位置に出す行。
pub const TREE_LOADING: &str = "読み込み中…";

/// 3 桁区切り（`1234567` → `1,234,567`）。
pub fn thousands(n: usize) -> String {
    let d = n.to_string();
    let mut out = String::with_capacity(d.len() + d.len() / 3);
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// I-005：「ファイル一覧を作成しています…（{n} 件）」（n は 3 桁区切り）。
pub fn i005_building(n: usize) -> String {
    format!("ファイル一覧を作成しています…（{} 件）", thousands(n))
}

/// ファイル名検索の件数欄：「{n} 件」、200 件を超えたら「200 件以上（上位 200 件を表示）」（S-17）。
pub fn count_label(total: usize) -> String {
    if total > 200 {
        "200 件以上（上位 200 件を表示）".to_string()
    } else {
        format!("{total} 件")
    }
}

/// E-201 の本文の 1 行目：「フォルダ「{path}」を開けません。」（原因は `cause_text`）。
pub fn e201_main(path: &str) -> String {
    format!("フォルダ「{path}」を開けません。")
}

/// E-201（SCR-018、OK だけ）。`path` は表示用（S-13 の置き換えは呼び出し側）。
pub fn e201_task(path: &str, kind: ErrorKind, code: u32) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Error,
        title: PRODUCT_NAME.to_string(),
        main: e201_main(path),
        content: cause_text(kind, code),
        expanded: None,
        buttons: vec![(BTN_OK, "OK".to_string())],
        default: BTN_OK,
        on_cancel: Some(BTN_OK),
    }
}

/// ステータスバー右側の項目（00_Screen_Common §3.3 No.2、No.3）。
pub const STATUS_READ_ONLY: &str = "読み取り専用";
pub const STATUS_DIRTY: &str = "● 未保存";

/// ファイル操作の種類（E-101〜E-104 の選択）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileOp {
    Open,
    Save,
}

/// 確認ダイアログの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmId {
    /// 未保存タブを閉じる（SCR-008）
    C004,
    /// 別名保存の上書き確認（SCR-009）
    C005,
    /// 外部変更後の上書き確認（SCR-011）
    C006,
}

impl ConfirmId {
    /// メッセージ ID（probe の `dialog`）。
    pub const fn code(self) -> &'static str {
        match self {
            ConfirmId::C004 => "C-004",
            ConfirmId::C005 => "C-005",
            ConfirmId::C006 => "C-006",
        }
    }
}

/// TaskDialog のボタン ID。システムの ID（IDOK＝1、IDCANCEL＝2 …）と重ならない値にする。
pub const BTN_SAVE_CLOSE: u32 = 101;
pub const BTN_DISCARD_CLOSE: u32 = 102;
pub const BTN_CANCEL: u32 = 103;
pub const BTN_OVERWRITE: u32 = 104;
pub const BTN_OK: u32 = 105;

/// 原因文（00_Screen_Common §3.2.3）。`Io`・その他は OS のエラーコード付き。
pub fn cause_text(kind: ErrorKind, code: u32) -> String {
    match kind {
        ErrorKind::NotFound => "ファイルまたはフォルダが見つかりません。".to_string(),
        ErrorKind::PermissionDenied => "アクセスが拒否されました。".to_string(),
        ErrorKind::Locked => "他のプログラムが使用中です。".to_string(),
        ErrorKind::DiskFull => "ディスクの空き容量が不足しています。".to_string(),
        ErrorKind::InvalidName => "名前またはパスが正しくありません。".to_string(),
        ErrorKind::AlreadyExists => "同じ名前の項目が既に存在します。".to_string(),
        ErrorKind::Spawn => "指定されたプログラムが見つからないか、起動できません。".to_string(),
        ErrorKind::Internal => "予期しないエラーが発生しました。".to_string(),
        ErrorKind::Io | ErrorKind::TooLarge | ErrorKind::InvalidEncoding | ErrorKind::Format => {
            format!("入出力エラーが発生しました（コード 0x{code:08X}）。")
        }
    }
}

/// 操作とエラーから表示するメッセージの ID を決める（probe の `dialog` にも使う）。
/// 内部エラー・取り消しは操作を問わず E-901。
pub fn error_id(op: FileOp, err: &CoreError) -> &'static str {
    if matches!(err, CoreError::Internal | CoreError::Cancelled)
        || err.kind() == ErrorKind::Internal
    {
        return "E-901";
    }
    match (op, err) {
        (FileOp::Open, CoreError::InvalidEncoding) => "E-101",
        (FileOp::Open, CoreError::TooLarge { .. }) => "E-102",
        (FileOp::Open, _) => "E-103",
        (FileOp::Save, _) => "E-104",
    }
}

/// E-101〜E-104・E-901 の TaskDialog（SCR-018：エラーアイコン、［OK］のみ）。
/// 主文＝1 文目、補足欄（`content`）＝原因文と補足、詳細（`expanded`）＝コード・種別・OS エラー。
pub fn error_task(op: FileOp, err: &CoreError, name: &str) -> TaskSpec {
    let id = error_id(op, err);
    let kind = err.kind();
    let code = err.code();
    let cause = cause_text(kind, code);
    let (main, mut content) = match id {
        "E-101" => (
            format!("「{name}」を開けません。"),
            "UTF-8 以外の文字コード、またはバイナリファイルは開けません。".to_string(),
        ),
        "E-102" => {
            let size = match err {
                CoreError::TooLarge { size } => *size,
                _ => 0,
            };
            (
                format!("「{name}」を開けません。"),
                format!(
                    "開けるファイルのサイズは 50 MB（50,000,000 バイト）までです。（このファイル：{size} バイト）"
                ),
            )
        }
        "E-103" => (format!("「{name}」を開けません。"), cause),
        "E-104" => (
            format!("「{name}」を保存できませんでした。"),
            format!("{cause}\n{E104_SUB}"),
        ),
        _ => (E901_MAIN.to_string(), format!("{cause}\n{E901_SUB}")),
    };
    if let CoreError::Platform(e) = err
        && let Some(b) = &e.backup
    {
        let file = b.file_name().map_or_else(
            || b.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        content.push_str(&format!("\n元のファイルは {file} に残っています。"));
    }
    TaskSpec {
        icon: TaskIcon::Error,
        title: PRODUCT_NAME.to_string(),
        main,
        content,
        expanded: Some(format!(
            "コード: {id} ／ 種別: {} ／ OS エラー: 0x{code:08X}",
            kind.name()
        )),
        buttons: vec![(BTN_OK, "OK".to_string())],
        default: BTN_OK,
        on_cancel: Some(BTN_OK),
    }
}

/// E-104 の補足（主文・原因文の後に続く）。
pub const E104_SUB: &str =
    "変更内容はタブに残っています。別の場所に保存する場合は「名前を付けて保存」を使ってください。";

/// C-004〜C-006 の TaskDialog（警告アイコン）。`path` はフルパス（C-004 は新規タブなら `None`）。
/// 既定ボタン・Esc／×：C-004＝保存して閉じる／キャンセル、C-005・C-006＝キャンセル／キャンセル（M-025 §4.1）。
pub fn confirm_task(id: ConfirmId, name: &str, path: Option<&Path>) -> TaskSpec {
    let (main, buttons, default) = match id {
        ConfirmId::C004 => (
            format!("「{name}」の変更を保存しますか？"),
            vec![
                (BTN_SAVE_CLOSE, "保存して閉じる(&S)".to_string()),
                (BTN_DISCARD_CLOSE, "保存せずに閉じる(&N)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ],
            BTN_SAVE_CLOSE,
        ),
        ConfirmId::C005 => (
            format!("「{name}」は既に存在します。上書きしますか？"),
            vec![
                (BTN_OVERWRITE, "上書きする(&O)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ],
            BTN_CANCEL,
        ),
        ConfirmId::C006 => (
            format!("「{name}」は IDE の外で変更されています。IDE の内容で上書きしますか？"),
            vec![
                (BTN_OVERWRITE, "上書きする(&O)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ],
            BTN_CANCEL,
        ),
    };
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main,
        content: path.map(|p| p.display().to_string()).unwrap_or_default(),
        expanded: None,
        buttons,
        default,
        on_cancel: Some(BTN_CANCEL),
    }
}

// ---------------------------------------------------------------------------
// 単位 #9：ツリーのファイル操作（data-model §3.3、research R-13、00_Screen_Common §3.2）。
// 名前・パスは表示のためだけに受け取る（原則 V）。名前は S-13 の置き換え後で出す（置き換え済みの
// 文字列を渡しても結果は変わらない）。

/// ツリーの行：削除の実行中に名前の右に出す（SCR-012 §4、FR-045）。
pub const TREE_DELETING: &str = "削除中…";
/// タブ：ディスク上に実体が無いタブの表示名の前に付ける印（FR-018、research R-08）。
pub const TAB_MISSING: &str = "[ディスク上に無し]";

/// ツリーの右クリックメニュー（SCR-001 §4：項目の ID は 1 から。ID ＝ 上から数えた順）。
pub const TREE_MENU_OPEN: (u32, &str, char) = (1, "開く(O)", 'O');
pub const TREE_MENU_NEW_FILE: (u32, &str, char) = (2, "新しいファイル(N)…", 'N');
pub const TREE_MENU_NEW_FOLDER: (u32, &str, char) = (3, "新しいフォルダ(D)…", 'D');
pub const TREE_MENU_RENAME: (u32, &str, char) = (4, "名前の変更(R)", 'R');
pub const TREE_MENU_DELETE: (u32, &str, char) = (5, "削除(L)", 'L');
pub const TREE_MENU_COPY_PATH: (u32, &str, char) = (6, "パスのコピー(P)", 'P');

/// 削除の確認（C-007）・完全削除の再確認（C-008）のボタンの ID（既存の ID と重ならない値）。
pub const BTN_RECYCLE: u32 = 106;
pub const BTN_DELETE_PERMANENT: u32 = 107;
/// C-007 のボタン：「ごみ箱へ移動(&D)」。
pub const BTN_RECYCLE_LABEL: &str = "ごみ箱へ移動(&D)";
/// C-008 のボタン：「完全に削除する(&D)」。
pub const BTN_DELETE_PERMANENT_LABEL: &str = "完全に削除する(&D)";
/// 取り消しのボタン（C-007・C-008 の既定・Esc）。
pub const BTN_CANCEL_LABEL: &str = "キャンセル";

/// ツリーの操作の種類（E-203 の「作成／名前変更／削除」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeOpKind {
    Create,
    Rename,
    Delete,
}

impl TreeOpKind {
    /// E-203 の動詞（「{name}」を{ここ}できませんでした。）。
    pub const fn verb(self) -> &'static str {
        match self {
            TreeOpKind::Create => "作成",
            TreeOpKind::Rename => "名前変更",
            TreeOpKind::Delete => "削除",
        }
    }
}

/// 名前の理由の文言（00_Screen_Common §3.2.4）。
pub fn name_reason_text(reason: NameReason) -> &'static str {
    match reason {
        NameReason::Empty => "名前を入力してください。",
        NameReason::InvalidChar => "次の文字は使えません：\\ / : * ? \" < > |",
        NameReason::Reserved => {
            "Windows で予約されている名前（CON、PRN、AUX、NUL、COM1〜9、LPT1〜9）は使えません。"
        }
        NameReason::Trailing => "名前の末尾にスペースやピリオドは使えません。",
        NameReason::Duplicate => {
            "同じフォルダに同じ名前（大文字小文字の違いを含む）の項目があります。"
        }
        NameReason::TooLong => "名前が長すぎます。",
    }
}

/// E-202：（主文「「{name}」は使えません。」、本文＝名前の理由）。
pub fn e202(name: &str, reason: NameReason) -> (String, String) {
    (
        format!("「{}」は使えません。", escape_display(name)),
        name_reason_text(reason).to_string(),
    )
}

/// E-202 の TaskDialog（エラーアイコン、［OK］のみ）。
pub fn e202_task(name: &str, reason: NameReason) -> TaskSpec {
    let (main, content) = e202(name, reason);
    ok_error_task(main, content, None)
}

/// E-203：（主文「「{name}」を{作成／名前変更／削除}できませんでした。」、本文＝§3.2.3 の原因文）。
pub fn e203(name: &str, op: TreeOpKind, kind: ErrorKind, code: u32) -> (String, String) {
    (
        format!(
            "「{}」を{}できませんでした。",
            escape_display(name),
            op.verb()
        ),
        cause_text(kind, code),
    )
}

/// E-203 の TaskDialog（エラーアイコン、［OK］のみ。詳細欄にコード・種別・OS エラー）。
pub fn e203_task(name: &str, op: TreeOpKind, kind: ErrorKind, code: u32) -> TaskSpec {
    let (main, content) = e203(name, op, kind, code);
    let detail = format!(
        "コード: E-203 ／ 種別: {} ／ OS エラー: 0x{code:08X}",
        kind.name()
    );
    ok_error_task(main, content, Some(detail))
}

fn ok_error_task(main: String, content: String, expanded: Option<String>) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Error,
        title: PRODUCT_NAME.to_string(),
        main,
        content,
        expanded,
        buttons: vec![(BTN_OK, "OK".to_string())],
        default: BTN_OK,
        on_cancel: Some(BTN_OK),
    }
}

/// C-007：（主文「「{name}」をごみ箱へ移動しますか？」、本文＝（フォルダ）配下の旨／（未保存 n>0）
/// タブの旨／フルパス。行は `\n` 区切り）。`plan` の名前・パスは S-13 の置き換え済み。
pub fn c007(plan: &DeletePlan) -> (String, String) {
    let main = format!("「{}」をごみ箱へ移動しますか？", plan.name_display);
    let mut lines: Vec<String> = Vec::with_capacity(3);
    if plan.is_dir {
        lines.push("フォルダ内のすべての項目も移動します。".to_string());
    }
    if plan.unsaved_tabs > 0 {
        lines.push(format!(
            "保存されていない変更のあるタブが {} 個あります。タブの内容は残ります。",
            plan.unsaved_tabs
        ));
    }
    lines.push(plan.path_display.clone());
    (main, lines.join("\n"))
}

/// C-008：（主文「「{name}」はごみ箱へ移動できません。完全に削除しますか？」、本文＝「この操作は元に
/// 戻せません。」／（フォルダ）配下の旨／フルパス）。
pub fn c008(plan: &DeletePlan) -> (String, String) {
    let main = format!(
        "「{}」はごみ箱へ移動できません。完全に削除しますか？",
        plan.name_display
    );
    let mut lines: Vec<String> = Vec::with_capacity(3);
    lines.push("この操作は元に戻せません。".to_string());
    if plan.is_dir {
        lines.push("フォルダ内のすべての項目も削除します。".to_string());
    }
    lines.push(plan.path_display.clone());
    (main, lines.join("\n"))
}

/// C-007 の TaskDialog（警告アイコン。既定・Esc＝キャンセル：SCR-012）。
pub fn c007_task(plan: &DeletePlan) -> TaskSpec {
    let (main, content) = c007(plan);
    delete_task(main, content, BTN_RECYCLE, BTN_RECYCLE_LABEL)
}

/// C-008 の TaskDialog（警告アイコン。既定・Esc＝キャンセル：SCR-013）。
pub fn c008_task(plan: &DeletePlan) -> TaskSpec {
    let (main, content) = c008(plan);
    delete_task(
        main,
        content,
        BTN_DELETE_PERMANENT,
        BTN_DELETE_PERMANENT_LABEL,
    )
}

fn delete_task(main: String, content: String, ok_id: u32, ok_label: &str) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main,
        content,
        expanded: None,
        buttons: vec![
            (ok_id, ok_label.to_string()),
            (BTN_CANCEL, BTN_CANCEL_LABEL.to_string()),
        ],
        default: BTN_CANCEL,
        on_cancel: Some(BTN_CANCEL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_match_design() {
        assert_eq!(title("無題-1"), "無題-1 — Ultra Lightweight IDE");
        assert_eq!(untitled(1), "無題-1");
        assert_eq!(untitled(12), "無題-12");
        assert_eq!(cursor_pos(1, 1), "行 1, 列 1");
        assert_eq!(cursor_pos(12, 345), "行 12, 列 345");
        assert_eq!(
            e901("予期しないエラーが発生しました。"),
            "内部エラーのため操作を実行できませんでした。予期しないエラーが発生しました。／IDE は動作を続けます。"
        );
    }

    #[test]
    fn tab_strings_match_design() {
        assert_eq!(untitled_tooltip(2), "無題-2（未保存）");
        assert_eq!(
            EMPTY_HINT,
            "Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+Shift+O でフォルダを開く"
        );
        assert_eq!(TAB_READ_ONLY, "[読み取り専用]");
        assert_eq!(
            [
                TAB_DIRTY_MARK,
                TAB_CLOSE_MARK,
                TAB_ARROW_LEFT,
                TAB_ARROW_RIGHT
            ],
            ["●", "×", "‹", "›"]
        );
        // タブのメニュー：ID は 1 から、アクセスキーはラベルの括弧内と一致する
        for (i, (id, label, access)) in [
            TAB_MENU_CLOSE,
            TAB_MENU_SAVE,
            TAB_MENU_SAVE_AS,
            TAB_MENU_COPY_PATH,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(id as usize, i + 1);
            assert!(label.ends_with(&format!("({access})")), "{label}");
        }
    }

    use std::path::PathBuf;
    use ulide_platform::PlatformError;

    fn plat(kind: ErrorKind, code: u32) -> CoreError {
        CoreError::Platform(PlatformError::new(kind, code, None))
    }

    #[test]
    fn notices_and_status_texts() {
        assert_eq!(
            i002_loading("a.txt", 42),
            "「a.txt」を読み込んでいます…（42%）"
        );
        assert_eq!(i009_saving("a.txt"), "「a.txt」を保存しています…");
        assert_eq!(
            I006_READ_ONLY,
            "このタブは読み取り専用です。編集した内容を保存するには「名前を付けて保存」を使ってください。"
        );
        assert_eq!(STATUS_READ_ONLY, "読み取り専用");
        assert_eq!(STATUS_DIRTY, "● 未保存");
        assert_eq!(
            [NOTICE_I002, NOTICE_I006, NOTICE_I009],
            ["I-002", "I-006", "I-009"]
        );
    }

    #[test]
    fn find_texts() {
        use ulide_core::search::CountLabel as L;
        assert_eq!(NOTICE_I004, "I-004");
        assert_eq!(NOTICE_I008, "I-008");
        assert_eq!(I004_NO_MATCH, "一致する箇所はありません");
        assert_eq!(i008_replaced(3), "3 件を置換しました。");
        assert_eq!(FIND_SEARCHING, "検索中…");
        assert_eq!(FIND_TRUNCATED, "100,000+");
        assert_eq!(count_text(L::Empty), None);
        assert_eq!(count_text(L::Searching).as_deref(), Some("検索中…"));
        assert_eq!(
            count_text(L::NoMatch).as_deref(),
            Some("一致する箇所はありません")
        );
        assert_eq!(count_text(L::Index { i: 2, n: 5 }).as_deref(), Some("2/5"));
        assert_eq!(
            count_text(L::IndexTruncated { i: 7 }).as_deref(),
            Some("7/100,000+")
        );
    }

    #[test]
    fn cause_texts_follow_the_table() {
        let t = |k| cause_text(k, 0x1F);
        assert_eq!(
            t(ErrorKind::NotFound),
            "ファイルまたはフォルダが見つかりません。"
        );
        assert_eq!(t(ErrorKind::PermissionDenied), "アクセスが拒否されました。");
        assert_eq!(t(ErrorKind::Locked), "他のプログラムが使用中です。");
        assert_eq!(
            t(ErrorKind::DiskFull),
            "ディスクの空き容量が不足しています。"
        );
        assert_eq!(
            t(ErrorKind::InvalidName),
            "名前またはパスが正しくありません。"
        );
        assert_eq!(
            t(ErrorKind::AlreadyExists),
            "同じ名前の項目が既に存在します。"
        );
        assert_eq!(
            t(ErrorKind::Spawn),
            "指定されたプログラムが見つからないか、起動できません。"
        );
        assert_eq!(t(ErrorKind::Internal), "予期しないエラーが発生しました。");
        assert_eq!(
            t(ErrorKind::Io),
            "入出力エラーが発生しました（コード 0x0000001F）。"
        );
        assert_eq!(t(ErrorKind::Format), t(ErrorKind::Io));
    }

    #[test]
    fn error_ids_by_operation() {
        use FileOp::{Open, Save};
        assert_eq!(error_id(Open, &CoreError::InvalidEncoding), "E-101");
        assert_eq!(error_id(Open, &CoreError::TooLarge { size: 1 }), "E-102");
        assert_eq!(error_id(Open, &plat(ErrorKind::NotFound, 2)), "E-103");
        assert_eq!(error_id(Save, &plat(ErrorKind::DiskFull, 112)), "E-104");
        assert_eq!(error_id(Save, &CoreError::Conflict), "E-104");
        for op in [Open, Save] {
            assert_eq!(error_id(op, &CoreError::Internal), "E-901");
            assert_eq!(error_id(op, &CoreError::Cancelled), "E-901");
            assert_eq!(error_id(op, &plat(ErrorKind::Internal, 0)), "E-901");
        }
    }

    #[test]
    fn e101_e102_texts() {
        let t = error_task(FileOp::Open, &CoreError::InvalidEncoding, "a.bin");
        assert_eq!(t.icon, TaskIcon::Error);
        assert_eq!(t.title, PRODUCT_NAME);
        assert_eq!(t.main, "「a.bin」を開けません。");
        assert_eq!(
            t.content,
            "UTF-8 以外の文字コード、またはバイナリファイルは開けません。"
        );
        assert_eq!(
            t.expanded.as_deref(),
            Some("コード: E-101 ／ 種別: InvalidEncoding ／ OS エラー: 0x00000000")
        );
        assert_eq!(t.buttons, vec![(BTN_OK, "OK".to_string())]);
        assert_eq!((t.default, t.on_cancel), (BTN_OK, Some(BTN_OK)));

        let t = error_task(
            FileOp::Open,
            &CoreError::TooLarge { size: 60_000_001 },
            "big.txt",
        );
        assert_eq!(t.main, "「big.txt」を開けません。");
        assert_eq!(
            t.content,
            "開けるファイルのサイズは 50 MB（50,000,000 バイト）までです。（このファイル：60000001 バイト）"
        );
        assert!(
            t.expanded
                .unwrap()
                .starts_with("コード: E-102 ／ 種別: TooLarge")
        );
    }

    #[test]
    fn e103_uses_the_cause_and_os_code() {
        let t = error_task(FileOp::Open, &plat(ErrorKind::Locked, 32), "a.txt");
        assert_eq!(t.main, "「a.txt」を開けません。");
        assert_eq!(t.content, "他のプログラムが使用中です。");
        assert_eq!(
            t.expanded.as_deref(),
            Some("コード: E-103 ／ 種別: Locked ／ OS エラー: 0x00000020")
        );
    }

    #[test]
    fn e104_has_cause_and_supplement() {
        let t = error_task(FileOp::Save, &plat(ErrorKind::DiskFull, 112), "a.txt");
        assert_eq!(t.main, "「a.txt」を保存できませんでした。");
        assert_eq!(
            t.content,
            "ディスクの空き容量が不足しています。\n変更内容はタブに残っています。別の場所に保存する場合は「名前を付けて保存」を使ってください。"
        );
        assert_eq!(
            t.expanded.as_deref(),
            Some("コード: E-104 ／ 種別: DiskFull ／ OS エラー: 0x00000070")
        );
    }

    #[test]
    fn e104_mentions_the_backup_file_name_only() {
        let mut pe = PlatformError::new(ErrorKind::Io, 1177, None);
        pe.backup = Some(PathBuf::from("C:\\work\\a.txt.bak"));
        let t = error_task(FileOp::Save, &CoreError::Platform(pe), "a.txt");
        assert!(
            t.content
                .ends_with("\n元のファイルは a.txt.bak に残っています。"),
            "{}",
            t.content
        );
        assert!(!t.content.contains("C:\\work"));
        // バックアップが無ければ付かない。
        let t = error_task(FileOp::Save, &plat(ErrorKind::Io, 5), "a.txt");
        assert!(!t.content.contains("元のファイルは"));
    }

    #[test]
    fn e901_text() {
        let t = error_task(FileOp::Save, &CoreError::Internal, "a.txt");
        assert_eq!(t.main, E901_MAIN);
        assert_eq!(
            t.content,
            "予期しないエラーが発生しました。\nIDE は動作を続けます。"
        );
        assert_eq!(
            t.expanded.as_deref(),
            Some("コード: E-901 ／ 種別: Internal ／ OS エラー: 0x00000000")
        );
    }

    #[test]
    fn c004_buttons_default_and_cancel() {
        let p = PathBuf::from("C:\\work\\main.rs");
        let t = confirm_task(ConfirmId::C004, "main.rs", Some(&p));
        assert_eq!(t.icon, TaskIcon::Warning);
        assert_eq!(t.title, PRODUCT_NAME);
        assert_eq!(t.main, "「main.rs」の変更を保存しますか？");
        assert_eq!(t.content, "C:\\work\\main.rs");
        assert_eq!(
            t.buttons,
            vec![
                (BTN_SAVE_CLOSE, "保存して閉じる(&S)".to_string()),
                (BTN_DISCARD_CLOSE, "保存せずに閉じる(&N)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ]
        );
        assert_eq!(t.default, BTN_SAVE_CLOSE);
        assert_eq!(t.on_cancel, Some(BTN_CANCEL));
        assert_eq!(t.expanded, None);
        // 新規タブ（パスなし）は補足なし。
        assert_eq!(confirm_task(ConfirmId::C004, "無題-1", None).content, "");
    }

    #[test]
    fn c005_c006_default_to_cancel() {
        let p = PathBuf::from("C:\\work\\main.rs");
        let t = confirm_task(ConfirmId::C005, "main.rs", Some(&p));
        assert_eq!(t.main, "「main.rs」は既に存在します。上書きしますか？");
        assert_eq!(t.content, "C:\\work\\main.rs");
        let t6 = confirm_task(ConfirmId::C006, "main.rs", Some(&p));
        assert_eq!(
            t6.main,
            "「main.rs」は IDE の外で変更されています。IDE の内容で上書きしますか？"
        );
        for t in [t, t6] {
            assert_eq!(
                t.buttons,
                vec![
                    (BTN_OVERWRITE, "上書きする(&O)".to_string()),
                    (BTN_CANCEL, "キャンセル".to_string()),
                ]
            );
            assert_eq!(t.default, BTN_CANCEL);
            assert_eq!(t.on_cancel, Some(BTN_CANCEL));
            assert_eq!(t.icon, TaskIcon::Warning);
        }
        assert_eq!(ConfirmId::C004.code(), "C-004");
        assert_eq!(ConfirmId::C005.code(), "C-005");
        assert_eq!(ConfirmId::C006.code(), "C-006");
    }

    #[test]
    fn button_ids_are_distinct_and_not_system_ids() {
        let ids = [
            BTN_SAVE_CLOSE,
            BTN_DISCARD_CLOSE,
            BTN_CANCEL,
            BTN_OVERWRITE,
            BTN_OK,
        ];
        for (i, a) in ids.iter().enumerate() {
            assert!(*a > 9);
            assert!(ids[i + 1..].iter().all(|b| a != b));
        }
    }

    #[test]
    fn menu_labels_are_consistent() {
        for i in 0..5 {
            let want = format!("{}({})", MENU_TITLES[i], MENU_ACCESS[i]);
            assert_eq!(MENU_BAR_LABELS[i], want);
        }
    }

    // ---- 単位 #8（data-model §5） ----

    #[test]
    fn unit8_texts_follow_the_table() {
        assert_eq!(I003_NO_FILE, "該当するファイルはありません");
        assert_eq!(
            i005_building(1234),
            "ファイル一覧を作成しています…（1,234 件）"
        );
        assert_eq!(i005_building(0), "ファイル一覧を作成しています…（0 件）");
        assert_eq!(
            i005_building(1_000_000),
            "ファイル一覧を作成しています…（1,000,000 件）"
        );
        assert_eq!(count_label(2), "2 件");
        assert_eq!(count_label(200), "200 件");
        assert_eq!(count_label(201), "200 件以上（上位 200 件を表示）");
        assert_eq!(TREE_UNREADABLE, "（読み取り不可）");
        assert_eq!(TREE_LOADING, "読み込み中…");
        assert_eq!(OPEN_FOLDER_TITLE, "フォルダを開く");
        assert!(I007_NO_WORKSPACE.contains("Ctrl+Shift+O"));
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(100_000), "100,000");
    }

    #[test]
    fn e201_is_an_error_with_ok_only_and_the_cause() {
        let t = e201_task(r"C:\ws", ErrorKind::PermissionDenied, 5);
        assert_eq!(t.icon, TaskIcon::Error);
        assert_eq!(t.main, r"フォルダ「C:\ws」を開けません。");
        assert_eq!(t.content, "アクセスが拒否されました。");
        assert_eq!(t.buttons, vec![(BTN_OK, "OK".to_string())]);
        assert_eq!(t.on_cancel, Some(BTN_OK));
    }

    // ---- 単位 #9：DL09〜DL12 と文言 ----

    fn plan(name: &str, path: &str, is_dir: bool, unsaved: usize) -> DeletePlan {
        DeletePlan {
            name_display: name.to_string(),
            path_display: path.to_string(),
            is_dir,
            unsaved_tabs: unsaved,
        }
    }

    #[test]
    fn dl09_c007_file_without_unsaved_is_main_and_path_only() {
        let (main, content) = c007(&plan("a.rs", r"C:\ws\a.rs", false, 0));
        assert_eq!(main, "「a.rs」をごみ箱へ移動しますか？");
        assert_eq!(content, r"C:\ws\a.rs");
    }

    #[test]
    fn dl10_c007_folder_with_two_unsaved_lists_all_lines() {
        let (main, content) = c007(&plan("src", r"C:\ws\src", true, 2));
        assert_eq!(main, "「src」をごみ箱へ移動しますか？");
        assert_eq!(
            content,
            "フォルダ内のすべての項目も移動します。\n\
             保存されていない変更のあるタブが 2 個あります。タブの内容は残ります。\n\
             C:\\ws\\src"
        );
        // 0 個なら「タブ」の行は出ない、ファイルなら「フォルダ内」の行は出ない
        let (_, c) = c007(&plan("src", r"C:\ws\src", true, 0));
        assert_eq!(c, "フォルダ内のすべての項目も移動します。\nC:\\ws\\src");
        let (_, c) = c007(&plan("a", r"C:\a", false, 3));
        assert_eq!(
            c,
            "保存されていない変更のあるタブが 3 個あります。タブの内容は残ります。\nC:\\a"
        );
    }

    #[test]
    fn dl11_c008_folder_has_irreversible_then_folder_line_then_path() {
        let (main, content) = c008(&plan("src", r"C:\ws\src", true, 5));
        assert_eq!(
            main,
            "「src」はごみ箱へ移動できません。完全に削除しますか？"
        );
        assert_eq!(
            content,
            "この操作は元に戻せません。\nフォルダ内のすべての項目も削除します。\nC:\\ws\\src"
        );
        // ファイルは「フォルダ内」の行なし。未保存タブの数は C-008 に出さない
        let (_, c) = c008(&plan("a.rs", r"C:\ws\a.rs", false, 5));
        assert_eq!(c, "この操作は元に戻せません。\nC:\\ws\\a.rs");
    }

    #[test]
    fn dl12_bidi_control_in_name_is_escaped_in_every_message() {
        let raw = "a\u{202E}b.txt";
        let want = r"a\u{202E}b.txt";
        assert_eq!(
            e202(raw, NameReason::Trailing).0,
            format!("「{want}」は使えません。")
        );
        assert!(
            e203(raw, TreeOpKind::Create, ErrorKind::Io, 1)
                .0
                .contains(want)
        );
        // DeletePlan は計画の段階で置き換え済み：二重に置き換えない
        let p = plan(want, r"C:\ws\a\u{202E}b.txt", false, 0);
        assert!(c007(&p).0.contains(want));
        assert!(!c007(&p).0.contains(r"\\u"));
        assert!(c008(&p).0.contains(want));
        // 置き換え済みの名前を e202 へ渡しても変わらない
        assert_eq!(
            e202(want, NameReason::Empty).0,
            format!("「{want}」は使えません。")
        );
    }

    #[test]
    fn e202_reasons_match_section_3_2_4() {
        let cases = [
            (NameReason::Empty, "名前を入力してください。"),
            (
                NameReason::InvalidChar,
                "次の文字は使えません：\\ / : * ? \" < > |",
            ),
            (
                NameReason::Reserved,
                "Windows で予約されている名前（CON、PRN、AUX、NUL、COM1〜9、LPT1〜9）は使えません。",
            ),
            (
                NameReason::Trailing,
                "名前の末尾にスペースやピリオドは使えません。",
            ),
            (
                NameReason::Duplicate,
                "同じフォルダに同じ名前（大文字小文字の違いを含む）の項目があります。",
            ),
            (NameReason::TooLong, "名前が長すぎます。"),
        ];
        for (r, text) in cases {
            let (main, content) = e202("x", r);
            assert_eq!(main, "「x」は使えません。", "{r:?}");
            assert_eq!(content, text, "{r:?}");
        }
        let t = e202_task("x", NameReason::Empty);
        assert_eq!(t.icon, TaskIcon::Error);
        assert_eq!(t.buttons, vec![(BTN_OK, "OK".to_string())]);
    }

    #[test]
    fn e203_names_the_operation_and_reuses_the_cause_text() {
        let cases = [
            (TreeOpKind::Create, "作成"),
            (TreeOpKind::Rename, "名前変更"),
            (TreeOpKind::Delete, "削除"),
        ];
        for (op, verb) in cases {
            let (main, content) = e203("a.rs", op, ErrorKind::PermissionDenied, 5);
            assert_eq!(main, format!("「a.rs」を{verb}できませんでした。"));
            assert_eq!(content, "アクセスが拒否されました。");
        }
        let (_, c) = e203("a", TreeOpKind::Rename, ErrorKind::Io, 0x20);
        assert_eq!(c, "入出力エラーが発生しました（コード 0x00000020）。");
        let (_, c) = e203("a", TreeOpKind::Delete, ErrorKind::Locked, 32);
        assert_eq!(c, "他のプログラムが使用中です。");
        let t = e203_task("a", TreeOpKind::Create, ErrorKind::DiskFull, 112);
        assert_eq!(t.icon, TaskIcon::Error);
        assert!(
            t.expanded
                .is_some_and(|e| e.contains("E-203") && e.contains("DiskFull"))
        );
    }

    #[test]
    fn delete_confirm_tasks_default_to_cancel() {
        let p = plan("src", r"C:\ws\src", true, 0);
        for (t, ok_id, ok_label) in [
            (c007_task(&p), BTN_RECYCLE, "ごみ箱へ移動(&D)"),
            (c008_task(&p), BTN_DELETE_PERMANENT, "完全に削除する(&D)"),
        ] {
            assert_eq!(t.icon, TaskIcon::Warning);
            assert_eq!(
                t.buttons,
                vec![
                    (ok_id, ok_label.to_string()),
                    (BTN_CANCEL, "キャンセル".to_string())
                ]
            );
            assert_eq!(t.default, BTN_CANCEL);
            assert_eq!(t.on_cancel, Some(BTN_CANCEL));
        }
    }

    #[test]
    fn tree_strings_and_menu_labels_match_design() {
        assert_eq!(TREE_DELETING, "削除中…");
        assert_eq!(TAB_MISSING, "[ディスク上に無し]");
        // ID は 1 から 6、アクセスキーはラベルの括弧内と一致する
        for (i, (id, label, access)) in [
            TREE_MENU_OPEN,
            TREE_MENU_NEW_FILE,
            TREE_MENU_NEW_FOLDER,
            TREE_MENU_RENAME,
            TREE_MENU_DELETE,
            TREE_MENU_COPY_PATH,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(id as usize, i + 1);
            assert!(label.contains(&format!("({access})")), "{label}");
        }
    }
}
