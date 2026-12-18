//! 画面の文言（M-036 の最小集合。A-022）。画面の文字列はここだけに置く。

use std::path::Path;

use ulide_core::CoreError;
use ulide_core::settings::Field;
use ulide_core::workspace::delete::DeletePlan;
use ulide_core::workspace::escape_display;
use ulide_core::workspace::name::NameReason;
use ulide_platform::ErrorKind;
use ulide_platform::ui::{SettingsTexts, TaskIcon, TaskSpec};

/// 製品名（タイトルバー・ダイアログのタイトル）。
pub const PRODUCT_NAME: &str = "Ultra Lightweight IDE";

/// ウィンドウのタイトル：「{name} — Ultra Lightweight IDE」。
pub fn title(name: &str) -> String {
    format!("{name} — {PRODUCT_NAME}")
}

/// ワークスペース未選択時のツリーの案内（00_Screen_Common §3.5）。
pub const TREE_HINT: &str = "フォルダが開かれていません（Ctrl+K Ctrl+O）";

/// ターミナルパネルの見出し。
pub const TERMINAL_HEADING: &str = "ターミナル";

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
    "Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+K Ctrl+O でフォルダを開く";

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
pub const MENU_BAR_LABELS: [&str; 6] = [
    "ファイル(F)",
    "編集(E)",
    "ワークスペース(W)",
    "表示(V)",
    "ターミナル(T)",
    "Git(G)",
];

/// ターミナル専用のウィンドウのメニューバーの見出し（［ターミナル(T)］だけ：020）。
pub const TERM_WINDOW_MENU_LABELS: [&str; 1] = ["ターミナル(T)"];

/// メニューの見出し（アクセスキーなし）。
pub const MENU_TITLES: [&str; 6] = [
    "ファイル",
    "編集",
    "ワークスペース",
    "表示",
    "ターミナル",
    "Git",
];

/// メニューのアクセスキー（`MENU_TITLES` と同じ並び）。
pub const MENU_ACCESS: [char; 6] = ['F', 'E', 'W', 'V', 'T', 'G'];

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
pub const NOTICE_I001: &str = "I-001";
pub const C010_TEXT: &str = "このファイルは IDE の外で変更されました。";
pub const BTN_KEEP: &str = "IDE の内容を保持(K)";
pub const BTN_RELOAD: &str = "ディスクから再読み込み(R)";
pub const NOTICE_W201: &str = "W-201";
pub const W201_TEXT: &str =
    "フォルダの変更を監視できません。IDE の外での変更が表示に反映されない場合があります。";
pub const ROOT_MISSING: &str = "（ディスク上に無し）";
pub const NOTICE_I002: &str = "I-002";
pub const NOTICE_I006: &str = "I-006";
pub const NOTICE_I009: &str = "I-009";
/// 通知の ID：2 段階のキー（Ctrl+K）の待機中（017 R-03）。
pub const NOTICE_CHORD_PENDING: &str = "CHORD-PENDING";
/// 通知の ID：2 段階のキーの第 2 キーに割り当てが無い（017 R-03）。
pub const NOTICE_CHORD_UNASSIGNED: &str = "CHORD-UNASSIGNED";
/// 2 段階のキーの待機中の表示（017 R-03）。
pub const CHORD_PENDING_TEXT: &str = "(Ctrl+K) が押されました。2 つ目のキーを待っています…";

/// 第 2 キー `key`（「X」「Ctrl+X」）に割り当てが無いときの表示（017 R-03）。
pub fn chord_unassigned(key: &str) -> String {
    format!("(Ctrl+K, {key}) にコマンドは割り当てられていません")
}

/// 外部変更による再読み込みが完了した通知（M-012、I-001）。
pub fn i001(name: &str) -> String {
    format!("「{name}」を IDE の外での変更に合わせて再読み込みしました。")
}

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
pub const I007_NO_WORKSPACE: &str = "フォルダが開かれていません。ファイル名で開くには、先にフォルダを開いてください（Ctrl+K Ctrl+O）。";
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

/// 行へ移動の案内（Ctrl+G）。`cur` は現在の行（1 始まり）、`total` は全行数。
pub fn goto_hint(cur: usize, total: usize) -> String {
    format!("行番号を入力（現在 {cur} 行目、全 {total} 行）。行:列 も可")
}

/// 行へ移動で入力が正しくないときの案内（入力欄は閉じない）。
pub fn goto_error(total: usize) -> String {
    format!("1〜{total} の行番号を入力してください")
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

// ---------------------------------------------------------------------------
// 単位 #11：クラッシュ復元・エラーログ（data-model §4、ui-app-recovery §1、00_Screen_Common C-003・
// W-101〜W-104）。パスは表示のためだけに受け取り、共通 §3.13 の制御文字のエスケープを通す（原則 V）。

/// 通知の ID：W-101〜W-104（probe の `notice`）。
pub const NOTICE_W101: &str = "W-101";
pub const NOTICE_W102: &str = "W-102";
pub const NOTICE_W103: &str = "W-103";
pub const NOTICE_W104: &str = "W-104";

/// C-003 のボタンの ID（既存の 101〜107 と重ならない値）。
pub const BTN_RESTORE: u32 = 121;
pub const BTN_DISCARD_RESTORE: u32 = 122;

/// W-101：データフォルダに書き込めず、自動退避を使えない。
pub fn w101() -> String {
    "未保存の内容の自動退避を使えません（データフォルダに書き込めません）。こまめに保存してください。"
        .to_string()
}

/// W-102：退避できるタブの数の上限に達した。
pub fn w102() -> String {
    "退避できるタブの数の上限に達しました。古いタブの自動退避を停止しています。".to_string()
}

/// W-103：「復元できない退避内容がありました（{n} 件）。場所：{フォルダのパス}」。
pub fn w103(n: usize, dir: &str) -> String {
    format!(
        "復元できない退避内容がありました（{n} 件）。場所：{}",
        escape_display(dir)
    )
}

/// W-104：「未保存の内容を自動退避できませんでした。{cause}（再試行しています）」（`cause` は
/// `cause_text` の戻り値）。
pub fn w104(cause: &str) -> String {
    format!("未保存の内容を自動退避できませんでした。{cause}（再試行しています）")
}

/// C-003 の主文（SCR-007）。
pub const C003_MAIN: &str =
    "前回、異常終了したウィンドウの未保存の内容が残っています。復元しますか？";

/// C-003 の TaskDialog（情報アイコン。SCR-007）。補足欄＝元のパス（または「無題-n」）と
/// 「退避日時：{ローカル時刻}（{i}/{n} 件目）」。既定＝［復元する］、Esc・×＝後で確認する
/// （`BTN_CANCEL`。ボタンは持たない）。
pub fn c003_task(path_or_name: &str, local_time: &str, i: usize, n: usize) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Info,
        title: PRODUCT_NAME.to_string(),
        main: C003_MAIN.to_string(),
        content: format!(
            "{}\n退避日時：{local_time}（{i}/{n} 件目）",
            escape_display(path_or_name)
        ),
        expanded: None,
        buttons: vec![
            (BTN_RESTORE, "復元する(&R)".to_string()),
            (BTN_DISCARD_RESTORE, "破棄する(&D)".to_string()),
        ],
        default: BTN_RESTORE,
        on_cancel: Some(BTN_CANCEL),
    }
}

/// 復元したタブの表示名：「{display}（復元）」。
pub fn restored_name(display: &str) -> String {
    format!("{display}（復元）")
}

// ---------------------------------------------------------------------------
// 単位 #12：ターミナル（contracts/ui-app-terminal.md §1、00_Screen_Common E-301・I-301・C-009、SCR-014）。

/// ターミナルの確認・エラーのダイアログの tag（既存の tag と重ならない値：R-15）。
pub const TERM_CLOSE_TAG: u32 = 16;
pub const TERM_ERROR_TAG: u32 = 17;

/// C-009 のボタン：「閉じる(C)」（既定はキャンセル 103。SCR-014 §2）。
pub const BTN_TERM_CLOSE: u32 = 131;
pub const BTN_TERM_CLOSE_LABEL: &str = "閉じる(&C)";

/// 見出しの右端：シェルが終了済み（SCR-001 §2.4 No.2）。
pub const TERMINAL_EXITED_TAG: &str = "[終了済み]";

/// I-301：ターミナルの最終行。
pub fn i301(code: i64) -> String {
    format!("[プロセスは終了しました（終了コード {code}）]")
}

/// E-301 の補足（主文の後に続く）。
pub const E301_SUB: &str = "設定でシェルを変更できます。";

/// E-301 の主文：「ターミナルを開けません。シェル「{shell}」を起動できませんでした。{cause}」。
/// `cause` は `e301_cause` の戻り値。補足は `E301_SUB`。
pub fn e301(shell: &str, cause: &str) -> String {
    format!(
        "ターミナルを開けません。シェル「{}」を起動できませんでした。{cause}",
        escape_display(shell)
    )
}

/// E-301 の `{cause}`（IF-001 §4：見つからない・起動できない＝Spawn、アクセス拒否、
/// 疑似コンソールなどを作れない＝Internal）。文は `cause_text` と同じ。
pub fn e301_cause(kind: ErrorKind, code: u32) -> String {
    cause_text(kind, code)
}

/// C-009 の主文・補足（SCR-014）。
pub const C009_MAIN: &str = "ターミナルでコマンドが実行中です。";
pub const C009_SUB: &str = "閉じると実行中のコマンドも終了します。";

/// C-009・C-002 の「実行中：{names}」の行（S-40：名前は最大 3 件、`total`（実行中の子プロセスの総数）が
/// 3 を超えたら「ほか {total − 3} 件」。名前が取れなければ `None`）。名前の方が総数より多くても溢れない。
pub fn c009_running(names: &[String], total: usize) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let shown: Vec<_> = names.iter().take(3).map(|n| escape_display(n)).collect();
    let mut line = format!("実行中：{}", shown.join("、"));
    if total > 3 {
        line.push_str(&format!("、ほか {} 件", total - 3));
    }
    Some(line)
}

/// E-301 のダイアログ（OK だけ：IF-001 §4、AC-072）。
pub fn e301_task(shell: &str, kind: ErrorKind, code: u32) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Error,
        title: PRODUCT_NAME.to_string(),
        main: e301(shell, &e301_cause(kind, code)),
        content: E301_SUB.to_string(),
        expanded: Some(format!(
            "コード: E-301 ／ 種別: {} ／ OS エラー: 0x{code:08X}",
            kind.name()
        )),
        buttons: vec![(BTN_OK, "OK".to_string())],
        default: BTN_OK,
        on_cancel: Some(BTN_OK),
    }
}

/// E-302 のダイアログの tag（既存の tag と重ならない値：020）。
pub const LAUNCH_ERROR_TAG: u32 = 21;

/// E-302（新しいターミナルウィンドウを起動できない。OK だけ：contracts/launch.md §3）。
/// 本文に原因、詳細欄にコード・種別・OS エラー（フォルダ・コマンドは載せない）。
pub fn e302_task(kind: ErrorKind, code: u32) -> TaskSpec {
    ok_error_task(
        "新しいターミナルウィンドウを開けませんでした。".to_string(),
        cause_text(kind, code),
        Some(format!(
            "コード: E-302 ／ 種別: {} ／ OS エラー: 0x{code:08X}",
            kind.name()
        )),
    )
}

/// ターミナル専用のウィンドウのタイトル：「{番号}: {シェル} — {フォルダ名} — ターミナル — 製品名」（TW13）。
/// `folder` は表示するフォルダ名（ドライブの直下はパスそのまま）。ターミナルが無いとき（`None`）は
/// 「ターミナル — 製品名」。
pub fn term_window_title(front: Option<(u32, &str)>, folder: &str) -> String {
    match front {
        // フォルダ名が取れない（ホームも無い）ときは、その区切りを省く
        Some((n, shell)) if folder.is_empty() => {
            format!(
                "{n}: {} — ターミナル — {PRODUCT_NAME}",
                escape_display(shell)
            )
        }
        Some((n, shell)) => format!(
            "{n}: {} — {} — ターミナル — {PRODUCT_NAME}",
            escape_display(shell),
            escape_display(folder)
        ),
        None => format!("ターミナル — {PRODUCT_NAME}"),
    }
}

/// C-009（SCR-014）：［閉じる(C)］［キャンセル］、既定はキャンセル。実行中の名前が無ければその行を省く（S-40）。
pub fn c009_task(names: &[String], total: usize) -> TaskSpec {
    let mut content = C009_SUB.to_string();
    if let Some(line) = c009_running(names, total) {
        content.push('\n');
        content.push_str(&line);
    }
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main: C009_MAIN.to_string(),
        content,
        expanded: None,
        buttons: vec![
            (BTN_TERM_CLOSE, BTN_TERM_CLOSE_LABEL.to_string()),
            (BTN_CANCEL, BTN_CANCEL_LABEL.to_string()),
        ],
        default: BTN_CANCEL,
        on_cancel: Some(BTN_CANCEL),
    }
}

// ---------------------------------------------------------------------------
// 単位 #14：アプリの終了（contracts/ui-app-exit.md §1、C-001・C-002、SCR-005・SCR-006）。

/// 終了時の確認ダイアログの tag（既存の tag と重ならない値：R-15）。
pub const EXIT_UNSAVED_TAG: u32 = 19;
pub const EXIT_RUNNING_TAG: u32 = 20;

/// C-001・C-002 のボタン（キャンセルは既存の `BTN_CANCEL` を使う）。
pub const BTN_SAVE_EXIT: u32 = 141;
pub const BTN_DISCARD_EXIT: u32 = 142;
pub const BTN_EXIT: u32 = 143;
pub const BTN_SAVE_EXIT_LABEL: &str = "保存して終了(&S)";
pub const BTN_DISCARD_EXIT_LABEL: &str = "保存せずに終了(&N)";
pub const BTN_EXIT_LABEL: &str = "終了する(&E)";

/// C-001 の主文（SCR-005）。
pub const C001_MAIN: &str = "保存されていない変更があります。終了する前に保存しますか？";
/// C-002 の主文・補足（SCR-006）。
pub const C002_MAIN: &str = "ターミナルでコマンドが実行中です。";
pub const C002_SUB: &str = "終了すると実行中のコマンドも終了します。";

/// C-001 の一覧に出す最大行数。
const EXIT_UNSAVED_MAX_LINES: usize = 10;

/// C-001 の未保存タブの一覧：1 タブ 1 行「{name} — {parent}」（親が無ければ `{name}` のみ）。
/// 最大 10 行、超過は最終行に「ほか {n} 件」。名前は `escape_display` で 1 行に保つ。
pub fn exit_unsaved_lines(rows: &[(String, Option<String>)]) -> String {
    let mut lines: Vec<String> = rows
        .iter()
        .take(EXIT_UNSAVED_MAX_LINES)
        .map(|(name, parent)| match parent {
            Some(p) => format!("{} — {}", escape_display(name), escape_display(p)),
            None => escape_display(name).into_owned(),
        })
        .collect();
    if rows.len() > EXIT_UNSAVED_MAX_LINES {
        lines.push(format!("ほか {} 件", rows.len() - EXIT_UNSAVED_MAX_LINES));
    }
    lines.join("\n")
}

/// C-001（SCR-005）：［保存して終了(S)］［保存せずに終了(N)］［キャンセル］、既定は保存して終了。
pub fn c001_task(rows: &[(String, Option<String>)]) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main: C001_MAIN.to_string(),
        content: exit_unsaved_lines(rows),
        expanded: None,
        buttons: vec![
            (BTN_SAVE_EXIT, BTN_SAVE_EXIT_LABEL.to_string()),
            (BTN_DISCARD_EXIT, BTN_DISCARD_EXIT_LABEL.to_string()),
            (BTN_CANCEL, BTN_CANCEL_LABEL.to_string()),
        ],
        default: BTN_SAVE_EXIT,
        on_cancel: Some(BTN_CANCEL),
    }
}

/// C-002（SCR-006）：［終了する(E)］［キャンセル］、既定はキャンセル。実行中の名前が無ければその行を省く。
pub fn c002_task(names: &[String], total: usize) -> TaskSpec {
    let mut content = C002_SUB.to_string();
    if let Some(line) = c009_running(names, total) {
        content.push('\n');
        content.push_str(&line);
    }
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main: C002_MAIN.to_string(),
        content,
        expanded: None,
        buttons: vec![
            (BTN_EXIT, BTN_EXIT_LABEL.to_string()),
            (BTN_CANCEL, BTN_CANCEL_LABEL.to_string()),
        ],
        default: BTN_CANCEL,
        on_cancel: Some(BTN_CANCEL),
    }
}

/// W-001：設定ファイルを読み込めなかった（SCR-001 の通知）。
pub const NOTICE_W001: &str = "W-001";
pub const W001_TEXT: &str = "設定ファイルを読み込めないため、既定の設定で起動しました。";
/// W-002：設定ファイルの一部の項目が正しくない。
pub const NOTICE_W002: &str = "W-002";
/// 項目名は最大 5 件、超過は「ほか {n} 件」。
pub fn w002(keys: &[String]) -> String {
    let shown: Vec<&str> = keys.iter().take(5).map(String::as_str).collect();
    let mut s = format!(
        "設定ファイルの次の項目が正しくないため、既定値を使っています：{}",
        shown.join("、")
    );
    if keys.len() > 5 {
        s.push_str(&format!(" ほか {} 件", keys.len() - 5));
    }
    s
}

/// 設定ダイアログ（SCR-004）の TaskDialog 用タグ。
pub const SETTINGS_TAG: u32 = 18;

/// E-401 のダイアログ（SCR-004 §4.1：項目名と許容範囲。OK だけ）。
pub fn e401_task(field: Field) -> TaskSpec {
    let (name, range) = match field {
        Field::EditorSize => (
            "エディタの文字サイズ".to_string(),
            "6〜72 の整数を入力してください。",
        ),
        Field::TerminalSize => (
            "ターミナルの文字サイズ".to_string(),
            "6〜72 の整数を入力してください。",
        ),
        Field::Shell => (
            "シェル".to_string(),
            "1〜260 文字で入力してください。制御文字と \" は使えません。",
        ),
        Field::ExcludeCount => (
            "表示・検索の除外対象".to_string(),
            "100 行以内で入力してください。",
        ),
        Field::ExcludeLine(n) => (
            format!("表示・検索の除外対象（{n} 行目）"),
            "1 行 260 文字以内で入力してください。先頭・末尾の /、..、\\ は使えません。",
        ),
        Field::EditorFont => ("エディタのフォント".to_string(), "一覧から選んでください。"),
        Field::TerminalFont => (
            "ターミナルのフォント".to_string(),
            "一覧から選んでください。",
        ),
    };
    TaskSpec {
        icon: TaskIcon::Error,
        title: PRODUCT_NAME.to_string(),
        main: format!("「{name}」の値が正しくありません。"),
        content: range.to_string(),
        expanded: Some("コード: E-401".to_string()),
        buttons: vec![(BTN_OK, "OK".to_string())],
        default: BTN_OK,
        on_cancel: Some(BTN_OK),
    }
}

/// E-402 のダイアログ（設定を保存できなかった。OK だけ）。
pub fn e402_task(kind: ErrorKind, code: u32) -> TaskSpec {
    TaskSpec {
        icon: TaskIcon::Error,
        title: PRODUCT_NAME.to_string(),
        main: "設定を保存できませんでした。".to_string(),
        content: format!(
            "{}／変更は IDE を終了するまで有効です。",
            cause_text(kind, code)
        ),
        expanded: Some(format!(
            "コード: E-402 ／ 種別: {} ／ OS エラー: 0x{code:08X}",
            kind.name()
        )),
        buttons: vec![(BTN_OK, "OK".to_string())],
        default: BTN_OK,
        on_cancel: Some(BTN_OK),
    }
}

/// 設定ダイアログの文言（SCR-004 §2）。
pub fn settings_texts() -> SettingsTexts {
    let s = |t: &str| t.to_string();
    SettingsTexts {
        title: s("設定"),
        group_view: s("表示"),
        group_editor: s("エディタ"),
        group_terminal: s("ターミナル"),
        group_workspace: s("ワークスペース"),
        label_theme: s("テーマ(&H):"),
        label_editor_font: s("フォント(&F):"),
        label_editor_size: s("文字サイズ(&S):"),
        label_eol: s("新規ファイルの改行(&L):"),
        label_terminal_font: s("フォント(&O):"),
        label_terminal_size: s("文字サイズ(&Z):"),
        label_shell: s("シェル(&E):"),
        label_exclude: s("表示・検索の除外対象(&X)（1 行に 1 つ。.git は常に除外）:"),
        units: s("ポイント（6〜72）"),
        browse: s("参照(&B)…"),
        reset: s("既定に戻す(&D)"),
        ok: s("OK"),
        cancel: s("キャンセル"),
        apply: s("適用(&A)"),
        browse_title: s("シェルを選択"),
        theme_items: [s("Windows の設定に従う"), s("ライト"), s("ダーク")],
        eol_items: [s("LF"), s("CRLF")],
        exe_filter: (s("実行ファイル (*.exe)"), s("*.exe")),
    }
}

/// ターミナルの右クリックメニュー（SCR-001 §4.5）：(ID, ラベル, アクセスキー)。
pub const TERM_MENU_COPY: (u32, &str, char) = (1, "コピー(C)", 'C');
pub const TERM_MENU_PASTE: (u32, &str, char) = (2, "貼り付け(P)", 'P');

// ---------------------------------------------------------------------------
// 単位 #21：Git の状態表示（contracts/ui-app.md §2、I-401〜I-404）。

/// 通知の ID：I-401〜I-404（probe の `notice`）。
pub const NOTICE_I401: &str = "I-401";
pub const I401_TEXT: &str = "Git が見つからないため、Git の状態を表示できません。";
pub const NOTICE_I402: &str = "I-402";
pub const I402_TEXT: &str = "このファイルに変更箇所はありません。";
pub const NOTICE_I403: &str = "I-403";
pub const I403_TEXT: &str = "設定（git.status）で Git の状態表示が無効になっています。";
pub const NOTICE_I404: &str = "I-404";
pub const I404_TEXT: &str = "開いているフォルダは Git リポジトリではありません。";

// ---------------------------------------------------------------------------
// 単位 #22：Git の差分ビュー・コンフリクト補助・変更破棄（contracts/ui-app.md §2、C-011・E-403・I-405〜I-413）。

/// 変更破棄の確認・失敗ダイアログの tag（既存の tag と重ならない値：022）。
pub const GIT_DISCARD_CONFIRM_TAG: u32 = 22;
pub const GIT_DISCARD_ERROR_TAG: u32 = 23;

/// C-011 のボタン：「変更を破棄(&D)」（既定はキャンセル 103）。
pub const BTN_GIT_DISCARD: u32 = 151;
pub const BTN_GIT_DISCARD_LABEL: &str = "変更を破棄(&D)";

/// C-011 の補足（未保存編集が無いとき／有るとき）。
pub const C011_SUB: &str = "変更は HEAD の状態に戻り、元に戻せません。";
/// C-011 の補足（ソース管理パネル「変更」セクションからの作業ツリー破棄：単位 #23 A-001）。
pub const C011_SUB_WORKTREE: &str =
    "作業ツリーの変更はインデックス（ステージ済み）の状態に戻り、元に戻せません。";
pub const C011_SUB_DIRTY: &str = "保存されていない編集も失われます。";

fn c011_task_with_sub(name: &str, sub: &str, dirty: bool) -> TaskSpec {
    let content = if dirty {
        format!("{sub}\n{C011_SUB_DIRTY}")
    } else {
        sub.to_string()
    };
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main: format!("「{}」の変更を破棄しますか？", escape_display(name)),
        content,
        expanded: None,
        buttons: vec![
            (BTN_GIT_DISCARD, BTN_GIT_DISCARD_LABEL.to_string()),
            (BTN_CANCEL, BTN_CANCEL_LABEL.to_string()),
        ],
        default: BTN_CANCEL,
        on_cancel: Some(BTN_CANCEL),
    }
}

/// C-011（変更破棄の確認・HEAD 基準）：警告アイコン、［変更を破棄(D)］［キャンセル］、既定・Esc＝キャンセル。
pub fn c011_task(name: &str, dirty: bool) -> TaskSpec {
    c011_task_with_sub(name, C011_SUB, dirty)
}

/// C-011（変更破棄の確認・インデックス基準・パネル「変更」セクション用：単位 #23 A-001）。
pub fn c011_worktree_task(name: &str, dirty: bool) -> TaskSpec {
    c011_task_with_sub(name, C011_SUB_WORKTREE, dirty)
}

/// E-403（変更破棄の失敗）：エラーアイコン、［OK］のみ。
pub fn e403_task(name: &str) -> TaskSpec {
    ok_error_task(
        format!("「{}」の変更を破棄できませんでした。", escape_display(name)),
        "Git の実行に失敗したか、タイムアウトしました。ファイルの状態を確認してください。"
            .to_string(),
        Some("コード: E-403".to_string()),
    )
}

/// 通知の ID：I-405〜I-413（probe の `notice`）。
pub const NOTICE_I405: &str = "I-405";
pub const I405_TEXT: &str = "このファイルに HEAD との差分はありません。";
pub const NOTICE_I406: &str = "I-406";
pub const I406_TEXT: &str =
    "保存済みの内容と HEAD の差分を表示しています（未保存の変更は含まれません）。";
pub const NOTICE_I407: &str = "I-407";
pub const I407_TEXT: &str = "バイナリファイルまたは大容量ファイルのため差分を表示できません。";
pub const NOTICE_I408: &str = "I-408";
pub const I408_TEXT: &str = "このファイルにコンフリクトはありません。";
pub const NOTICE_I409: &str = "I-409";
pub const I409_TEXT: &str = "コンフリクト箇所の中にカーソルを置いてから実行してください。";
pub const NOTICE_I410: &str = "I-410";
pub const I410_TEXT: &str =
    "このファイルは変更破棄の対象外です（HEAD に存在する追跡済み変更ファイルのみ破棄できます）。";
pub const NOTICE_I411: &str = "I-411";
pub const NOTICE_I412: &str = "I-412";
pub const I412_TEXT: &str = "差分を取得できませんでした（タイムアウトまたはエラー）。";
pub const NOTICE_I413: &str = "I-413";
pub const I413_TEXT: &str =
    "このファイルは差分表示の対象外です（Git 管理下の追跡済みファイルを開いてください）。";

/// I-411：「「{name}」の変更を破棄しました。」
pub fn i411(name: &str) -> String {
    format!("「{}」の変更を破棄しました。", escape_display(name))
}

// ---------------------------------------------------------------------------
// 単位 #23：Git ソース管理パネル・基本操作（contracts/ui-app.md §4〜§5、E-404〜E-406・I-414〜I-422）。
// どの関数もファイルの内容を受け取らない（原則 V）。表示名は `escape_display` で無害化する。

/// コミット・ブランチ・ステージ失敗ダイアログの tag（既存の tag と重ならない値：023）。
pub const GIT_COMMIT_ERROR_TAG: u32 = 24;
pub const GIT_BRANCH_ERROR_TAG: u32 = 25;
pub const GIT_STAGE_ERROR_TAG: u32 = 26;

/// E-404（コミット作成の失敗：SCR-018、エラーアイコン、［OK］のみ）。
pub fn e404_task(cause: &str) -> TaskSpec {
    ok_error_task(
        "コミットを作成できませんでした。".to_string(),
        cause.to_string(),
        Some("コード: E-404".to_string()),
    )
}

/// E-405（ブランチ切替／作成の失敗：SCR-018、エラーアイコン、［OK］のみ）。
pub fn e405_task(cause: &str) -> TaskSpec {
    ok_error_task(
        "ブランチを切り替え／作成できませんでした。".to_string(),
        cause.to_string(),
        Some("コード: E-405".to_string()),
    )
}

/// E-406（ステージ／アンステージの失敗：SCR-018、エラーアイコン、［OK］のみ）。
pub fn e406_task(cause: &str) -> TaskSpec {
    ok_error_task(
        "変更のステージ／アンステージに失敗しました。".to_string(),
        cause.to_string(),
        Some("コード: E-406".to_string()),
    )
}

/// Git 書き込み操作の失敗原因文（`GitOpErrorKind` に対応）。
pub const GIT_ERR_IDENTITY: &str =
    "Git のユーザー名・メールアドレス（user.name / user.email）が設定されていません。";
pub const GIT_ERR_CHECKOUT_CONFLICT: &str =
    "未コミットの変更が切替先と競合しているため切り替えられませんでした。";
pub const GIT_ERR_BRANCH_EXISTS: &str = "同名のブランチが既に存在します。";
pub const GIT_ERR_INDEX_LOCKED: &str =
    "別の Git 操作がリポジトリをロックしています。しばらく待ってから再実行してください。";
pub const GIT_ERR_TIMEOUT: &str = "Git コマンドの実行がタイムアウトしました。";
pub const GIT_ERR_GENERIC: &str =
    "Git コマンドの実行に失敗しました。リポジトリの状態を確認してください。";

/// 通知の ID：I-414〜I-422（probe の `notice`）。
pub const NOTICE_I414: &str = "I-414";
pub const I414_TEXT: &str = "コミットメッセージを入力してください。";
pub const NOTICE_I415: &str = "I-415";
pub const I415_TEXT: &str = "ステージ済みの変更がありません。先に変更をステージしてください。";
pub const NOTICE_I416: &str = "I-416";
pub const I416_TEXT: &str = "未解決のコンフリクトがあるためコミットできません。";
pub const NOTICE_I417: &str = "I-417";
pub const I417_TEXT: &str = "コミットを作成しました。";
pub const NOTICE_I418: &str = "I-418";
pub const NOTICE_I419: &str = "I-419";
pub const NOTICE_I420: &str = "I-420";
pub const I420_TEXT: &str = "このファイルはステージ／アンステージの対象外です。";
pub const NOTICE_I421: &str = "I-421";
pub const I421_TEXT: &str = "現在別の Git 操作を実行中です。完了までお待ちください。";
pub const NOTICE_I422: &str = "I-422";
pub const I422_TEXT: &str = "対象の変更はありません。";

/// I-418：「ブランチ「{name}」へ切り替えました。」
pub fn i418(name: &str) -> String {
    format!("ブランチ「{}」へ切り替えました。", escape_display(name))
}

/// I-419：「新しいブランチ「{name}」を作成して切り替えました。」
pub fn i419(name: &str) -> String {
    format!(
        "新しいブランチ「{}」を作成して切り替えました。",
        escape_display(name)
    )
}

/// ソース管理パネルの UI 文言。
pub const SC_HEADING: &str = "ソース管理";
pub const SC_COMMIT_PLACEHOLDER: &str = "コミットメッセージ (Ctrl+Enter)";
pub const SC_COMMIT_BTN: &str = "コミット";
pub fn sc_commit_btn_count(n: usize) -> String {
    format!("コミット ({n})")
}
pub const SC_SEC_CONFLICTS: &str = "マージの変更";
pub const SC_SEC_STAGED: &str = "ステージ済みの変更";
pub const SC_SEC_CHANGES: &str = "変更";
pub const SC_EMPTY_NO_WS: &str = "フォルダが開かれていません";
pub const SC_EMPTY_NOT_REPO: &str = "Git リポジトリではありません";
pub const SC_EMPTY_NOT_INSTALLED: &str = "Git が見つかりません";
pub const SC_EMPTY_DISABLED: &str = "設定で Git 連携が無効です";
pub const SC_EMPTY_CLEAN: &str = "変更はありません";

/// ソース管理パネルの右クリックメニュー：(ID, ラベル, アクセスキー)。ID は 1 始まり。
pub const SC_MENU_DIFF: (u32, &str, char) = (1, "差分を表示(D)", 'D');
pub const SC_MENU_OPEN: (u32, &str, char) = (2, "ファイルを開く(O)", 'O');
pub const SC_MENU_STAGE: (u32, &str, char) = (3, "ステージ(S)", 'S');
pub const SC_MENU_UNSTAGE: (u32, &str, char) = (4, "アンステージ(U)", 'U');
pub const SC_MENU_DISCARD: (u32, &str, char) = (5, "変更を破棄(X)...", 'X');

/// ブランチ切替／作成オーバーレイの UI 文言。
pub const BP_PLACEHOLDER: &str = "ブランチ名で絞り込み、または新規作成…";
pub const BP_LOADING: &str = "ブランチ一覧を読み込み中…";
pub const BP_EMPTY: &str = "ローカルブランチがありません。名前を入力して作成できます";
pub const BP_NO_MATCH: &str = "一致するブランチはありません";
pub const BP_INVALID_NAME: &str = "無効なブランチ名です（空白・先頭 -・..・.lock 等は使えません）";

/// ブランチ新規作成行のラベル：「＋ 新しいブランチ「{name}」を作成して切替」。
pub fn bp_create_label(name: &str) -> String {
    format!(
        "＋ 新しいブランチ「{}」を作成して切替",
        escape_display(name)
    )
}

// ---------------------------------------------------------------------------
// 単位 #24：Git リモート同期・Stash・ファイル履歴・Blame（contracts/ui-app.md §3、
// C-012・E-407・E-408・I-423〜I-435）。どの関数もファイル内容や資格情報を受け取らない（原則 V）。
// 表示文字列は `escape_display` で無害化する。

/// リモート操作・Stash 確認／失敗ダイアログの tag（既存の tag と重ならない値：024）。
pub const GIT_REMOTE_ERROR_TAG: u32 = 27;
pub const GIT_STASH_CONFIRM_TAG: u32 = 28;
pub const GIT_STASH_ERROR_TAG: u32 = 29;

/// C-012（Stash 削除確認）のボタン ID・ラベル（既存の ID と重ならない値）。
pub const BTN_GIT_STASH_DROP: u32 = 152;
pub const BTN_GIT_STASH_DROP_LABEL: &str = "削除する(&D)";

/// C-012（Stash 削除確認：警告アイコン、［削除する(&D)］［キャンセル］、既定・Esc＝キャンセル）。
pub fn c012_stash_drop_task(stash_ref: &str, message: &str) -> TaskSpec {
    let content = if message.is_empty() {
        "この操作は元に戻せません。".to_string()
    } else {
        format!("この操作は元に戻せません。\n{}", escape_display(message))
    };
    TaskSpec {
        icon: TaskIcon::Warning,
        title: PRODUCT_NAME.to_string(),
        main: format!("「{}」を削除しますか？", escape_display(stash_ref)),
        content,
        expanded: None,
        buttons: vec![
            (BTN_GIT_STASH_DROP, BTN_GIT_STASH_DROP_LABEL.to_string()),
            (BTN_CANCEL, BTN_CANCEL_LABEL.to_string()),
        ],
        default: BTN_CANCEL,
        on_cancel: Some(BTN_CANCEL),
    }
}

/// E-407（リモート操作失敗：SCR-018、エラーアイコン、［OK］のみ）。
pub fn e407_remote_task(op_label: &str, cause: &str) -> TaskSpec {
    ok_error_task(
        format!("リモート{op_label}に失敗しました。"),
        cause.to_string(),
        Some("コード: E-407".to_string()),
    )
}

/// E-408（Stash 操作失敗：SCR-018、エラーアイコン、［OK］のみ）。
pub fn e408_stash_task(cause: &str) -> TaskSpec {
    ok_error_task(
        "Stash 操作に失敗しました。".to_string(),
        cause.to_string(),
        Some("コード: E-408".to_string()),
    )
}

/// リモート・Stash 操作の失敗原因文。
pub const GIT_ERR_NO_UPSTREAM: &str = "現在のブランチに上流ブランチが設定されていません。ターミナルで上流ブランチを設定してから実行してください。";
pub const GIT_ERR_NO_REMOTE: &str = "リモートリポジトリが設定されていません。";
pub const GIT_ERR_DIVERGED: &str = "ローカルとリモートが分岐しているため早送りプルできません。ターミナルでマージまたはリベースしてください。";
pub const GIT_ERR_NON_FAST_FORWARD: &str =
    "リモートに新しい変更があるためプッシュできません。先にプルしてから再実行してください。";
pub const GIT_ERR_AUTH_FAILED: &str =
    "リモートの認証に失敗しました。ターミナルで認証設定（資格情報・SSH 鍵）を確認してください。";
pub const GIT_ERR_NETWORK: &str =
    "リモートリポジトリへ接続できませんでした。ネットワーク接続とリモート設定を確認してください。";
pub const GIT_ERR_NOTHING_TO_STASH: &str = "退避できる変更がありません。";
pub const GIT_ERR_STASH_CONFLICT: &str =
    "作業ツリーの変更と競合したため Stash を適用できませんでした。";

/// 通知の ID：I-423〜I-435（probe の `notice`）。
pub const NOTICE_I423: &str = "I-423";
pub const I423_FETCHING: &str = "リモートからフェッチしています…";
pub const I423_PULLING: &str = "リモートからプルしています…";
pub const I423_PUSHING: &str = "リモートへプッシュしています…";
pub const NOTICE_I424: &str = "I-424";
pub const I424_TEXT: &str = "リモートからフェッチしました。";
pub const NOTICE_I425: &str = "I-425";
pub const I425_TEXT: &str = "リモートからプルしました。";
pub const NOTICE_I426: &str = "I-426";
pub const I426_TEXT: &str = "リモートへプッシュしました。";
pub const NOTICE_I427: &str = "I-427";
pub const I427_TEXT: &str =
    "切り離された HEAD 状態ではプル／プッシュできません。ブランチに切り替えてください。";
pub const NOTICE_I428: &str = "I-428";
pub const I428_TEXT: &str = "コミットが存在しないためプッシュできません。";
pub const NOTICE_I429: &str = "I-429";
pub const I429_TEXT: &str = "現在の変更を Stash に保存しました。";
pub const NOTICE_I430: &str = "I-430";
pub const I430_TEXT: &str = "Stash を適用しました。";
pub const NOTICE_I431: &str = "I-431";
pub const I431_TEXT: &str = "Stash をポップしました。";
pub const NOTICE_I432: &str = "I-432";
pub const I432_TEXT: &str = "Stash を削除しました。";
pub const NOTICE_I433: &str = "I-433";
pub const I433_TEXT: &str =
    "このファイルの履歴はありません（コミット済みの追跡ファイルを開いてください）。";
pub const NOTICE_I434: &str = "I-434";
pub const I434_TEXT: &str =
    "このファイルの Blame を表示できません（コミット済みの追跡ファイルを開いてください）。";
pub const NOTICE_I435: &str = "I-435";
pub const I435_TEXT: &str = "この行にはコミット履歴がありません。";

/// Stash 保存／一覧オーバーレイの UI 文言。
pub const SP_PLACEHOLDER: &str = "Stash を絞り込み、または保存メッセージを入力…";
pub const SP_LOADING: &str = "Stash 一覧を読み込み中…";
pub const SP_EMPTY: &str = "保存された Stash はありません";
pub const SP_NO_MATCH: &str = "一致する Stash はありません";
pub const SP_SAVE_DEFAULT: &str = "＋ 現在の変更を Stash に保存";
pub const SP_FOOTER_HINT: &str = "Enter: 適用  Shift+Enter: ポップ  Del: 削除";

/// Stash 保存行のラベル（メッセージ入力時）：「＋ 現在の変更を Stash に保存：「{msg}」」。
pub fn sp_save_with_msg(msg: &str) -> String {
    format!("＋ 現在の変更を Stash に保存：「{}」", escape_display(msg))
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
            "Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+K Ctrl+O でフォルダを開く"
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
        assert_eq!(MENU_BAR_LABELS.len(), 6);
        assert_eq!(MENU_TITLES.len(), 6);
        assert_eq!(MENU_ACCESS.len(), 6);
        for i in 0..MENU_BAR_LABELS.len() {
            let want = format!("{}({})", MENU_TITLES[i], MENU_ACCESS[i]);
            assert_eq!(MENU_BAR_LABELS[i], want);
        }
        assert_eq!(MENU_BAR_LABELS[5], "Git(G)");
        assert_eq!(TERM_WINDOW_MENU_LABELS, ["ターミナル(T)"]);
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
        assert!(I007_NO_WORKSPACE.contains("Ctrl+K Ctrl+O"));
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

    // ---- 単位 #11：MS01〜MS08（ui-app-recovery §1） ----

    #[test]
    fn ms01_c003_task_layout() {
        let t = c003_task(r"C:\work\a.rs", "2026/11/27 10:30:12", 1, 3);
        assert_eq!(t.icon, TaskIcon::Info);
        assert_eq!(t.title, PRODUCT_NAME);
        assert_eq!(
            t.main,
            "前回、異常終了したウィンドウの未保存の内容が残っています。復元しますか？"
        );
        assert_eq!(
            t.content,
            "C:\\work\\a.rs\n退避日時：2026/11/27 10:30:12（1/3 件目）"
        );
        assert_eq!(
            t.buttons,
            vec![
                (BTN_RESTORE, "復元する(&R)".to_string()),
                (BTN_DISCARD_RESTORE, "破棄する(&D)".to_string()),
            ]
        );
        assert_eq!(t.default, BTN_RESTORE);
        // Esc・× は取り消し（後で確認する）。
        assert!(t.on_cancel.is_some());
        assert_eq!(t.expanded, None);
        // 新規タブ（パスなし）は「無題-n」。
        let t = c003_task("無題-2", "2026/11/27 10:30:12", 2, 3);
        assert!(t.content.starts_with("無題-2\n"));
        assert!(t.content.ends_with("（2/3 件目）"));
    }

    #[test]
    fn ms02_control_chars_in_paths_are_escaped() {
        let raw = "C:\\a\u{202E}b.rs";
        let want = r"C:\a\u{202E}b.rs";
        let t = c003_task(raw, "t", 1, 1);
        assert!(t.content.starts_with(want), "{}", t.content);
        assert!(!t.content.contains('\u{202E}'));
        let w = w103(1, raw);
        assert!(w.ends_with(want), "{w}");
        assert!(!w.contains('\u{202E}'));
    }

    #[test]
    fn ms03_w101_text() {
        assert_eq!(
            w101(),
            "未保存の内容の自動退避を使えません（データフォルダに書き込めません）。こまめに保存してください。"
        );
    }

    #[test]
    fn ms04_w102_text() {
        assert_eq!(
            w102(),
            "退避できるタブの数の上限に達しました。古いタブの自動退避を停止しています。"
        );
    }

    #[test]
    fn ms05_w103_has_count_and_place() {
        assert_eq!(
            w103(2, r"C:\d\UltraLightIDE\recovery\X"),
            "復元できない退避内容がありました（2 件）。場所：C:\\d\\UltraLightIDE\\recovery\\X"
        );
    }

    #[test]
    fn ms06_w104_has_cause_and_retry() {
        assert_eq!(
            w104(&cause_text(ErrorKind::DiskFull, 0x70)),
            "未保存の内容を自動退避できませんでした。ディスクの空き容量が不足しています。（再試行しています）"
        );
    }

    #[test]
    fn ms07_restored_name() {
        assert_eq!(restored_name("main.rs"), "main.rs（復元）");
        assert_eq!(restored_name("無題-1"), "無題-1（復元）");
    }

    #[test]
    fn ms08_button_ids_do_not_collide() {
        assert_eq!((BTN_RESTORE, BTN_DISCARD_RESTORE), (121, 122));
        let existing = [
            BTN_SAVE_CLOSE,
            BTN_DISCARD_CLOSE,
            BTN_CANCEL,
            BTN_OVERWRITE,
            BTN_OK,
            BTN_RECYCLE,
            BTN_DELETE_PERMANENT,
        ];
        assert!(!existing.contains(&BTN_RESTORE));
        assert!(!existing.contains(&BTN_DISCARD_RESTORE));
        assert_eq!(
            [NOTICE_W101, NOTICE_W102, NOTICE_W103, NOTICE_W104],
            ["W-101", "W-102", "W-103", "W-104"]
        );
    }

    #[test]
    fn ui01_w002_caps_at_five_keys() {
        let k = |n: usize| -> Vec<String> {
            ["a", "b", "c", "d", "e", "f", "g"][..n]
                .iter()
                .map(|s| s.to_string())
                .collect()
        };
        let head = "設定ファイルの次の項目が正しくないため、既定値を使っています：";
        assert_eq!(w002(&k(4)), format!("{head}a、b、c、d"));
        assert_eq!(w002(&k(5)), format!("{head}a、b、c、d、e"));
        assert_eq!(w002(&k(6)), format!("{head}a、b、c、d、e ほか 1 件"));
        assert_eq!(w002(&k(7)), format!("{head}a、b、c、d、e ほか 2 件"));
        assert_eq!((NOTICE_W001, NOTICE_W002), ("W-001", "W-002"));
    }

    #[test]
    fn ui02_e401_texts_for_every_field() {
        let r = "6〜72 の整数を入力してください。";
        let cases = [
            (Field::EditorSize, "エディタの文字サイズ", r.to_string()),
            (Field::TerminalSize, "ターミナルの文字サイズ", r.to_string()),
            (
                Field::Shell,
                "シェル",
                "1〜260 文字で入力してください。制御文字と \" は使えません。".to_string(),
            ),
            (
                Field::ExcludeCount,
                "表示・検索の除外対象",
                "100 行以内で入力してください。".to_string(),
            ),
            (
                Field::ExcludeLine(3),
                "表示・検索の除外対象（3 行目）",
                "1 行 260 文字以内で入力してください。先頭・末尾の /、..、\\ は使えません。"
                    .to_string(),
            ),
            (
                Field::EditorFont,
                "エディタのフォント",
                "一覧から選んでください。".to_string(),
            ),
            (
                Field::TerminalFont,
                "ターミナルのフォント",
                "一覧から選んでください。".to_string(),
            ),
        ];
        for (f, name, content) in cases {
            let t = e401_task(f);
            assert_eq!(t.main, format!("「{name}」の値が正しくありません。"));
            assert_eq!(t.content, content);
            assert_eq!(t.buttons.len(), 1);
            assert!(matches!(t.icon, TaskIcon::Error));
        }
    }

    #[test]
    fn ui03_e402_has_cause_and_suffix() {
        let t = e402_task(ErrorKind::PermissionDenied, 5);
        assert_eq!(t.main, "設定を保存できませんでした。");
        assert_eq!(
            t.content,
            "アクセスが拒否されました。／変更は IDE を終了するまで有効です。"
        );
        assert_eq!(t.buttons.len(), 1);
    }

    #[test]
    fn ui04_settings_access_keys_are_unique() {
        let t = settings_texts();
        let labels = [
            &t.label_theme,
            &t.label_editor_font,
            &t.label_editor_size,
            &t.label_eol,
            &t.label_terminal_font,
            &t.label_terminal_size,
            &t.label_shell,
            &t.label_exclude,
            &t.browse,
            &t.reset,
            &t.apply,
        ];
        let mut keys = Vec::new();
        for l in labels {
            let i = l.find('&').expect("アクセスキーがある");
            keys.push(l[i + 1..].chars().next().unwrap().to_ascii_uppercase());
        }
        let mut u = keys.clone();
        u.sort_unstable();
        u.dedup();
        assert_eq!(u.len(), keys.len(), "{keys:?}");
        for l in [
            &t.title,
            &t.group_view,
            &t.group_editor,
            &t.group_terminal,
            &t.group_workspace,
            &t.units,
            &t.ok,
            &t.cancel,
            &t.browse_title,
        ] {
            assert!(!l.is_empty());
        }
        assert!(
            t.theme_items
                .iter()
                .chain(t.eol_items.iter())
                .all(|x| !x.is_empty())
        );
        assert_eq!(SETTINGS_TAG, 18);
    }

    #[test]
    fn ms09_terminal_texts() {
        assert_eq!(TERMINAL_EXITED_TAG, "[終了済み]");
        assert_eq!(i301(0), "[プロセスは終了しました（終了コード 0）]");
        assert_eq!(i301(-1), "[プロセスは終了しました（終了コード -1）]");
        let cause = e301_cause(ErrorKind::Spawn, 2);
        assert_eq!(
            e301("cmd.exe", &cause),
            "ターミナルを開けません。シェル「cmd.exe」を起動できませんでした。指定されたプログラムが見つからないか、起動できません。"
        );
        assert_eq!(E301_SUB, "設定でシェルを変更できます。");
        assert_eq!(
            e301_cause(ErrorKind::PermissionDenied, 5),
            "アクセスが拒否されました。"
        );
        assert_eq!(
            e301_cause(ErrorKind::Internal, 0x8007_0057),
            "予期しないエラーが発生しました。"
        );
        // シェルの名前の制御文字はエスケープする（原則 V）。
        assert!(!e301("a\u{202E}b", "x").contains('\u{202E}'));
    }

    #[test]
    fn ms10_c009() {
        assert_eq!(C009_MAIN, "ターミナルでコマンドが実行中です。");
        assert_eq!(C009_SUB, "閉じると実行中のコマンドも終了します。");
        assert_eq!(c009_running(&[], 0), None);
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            c009_running(&n(&["PING.EXE"]), 1).as_deref(),
            Some("実行中：PING.EXE")
        );
        assert_eq!(
            c009_running(&n(&["a.exe", "b.exe", "c.exe"]), 3).as_deref(),
            Some("実行中：a.exe、b.exe、c.exe")
        );
        assert_eq!(
            c009_running(&n(&["a", "b", "c"]), 5).as_deref(),
            Some("実行中：a、b、c、ほか 2 件")
        );
        // 境界：0・1・3・4 件。総数は分かるが名前が取れない → 行を省く
        assert_eq!(c009_running(&[], 5), None);
        assert_eq!(
            c009_running(&n(&["a", "b", "c"]), 4).as_deref(),
            Some("実行中：a、b、c、ほか 1 件")
        );
        // 名前の方が総数より多い競合：引き算で溢れず、「ほか」も出さない
        assert_eq!(
            c009_running(&n(&["a", "b", "c", "d"]), 2).as_deref(),
            Some("実行中：a、b、c")
        );
        assert_eq!(c009_running(&n(&["a"]), 0).as_deref(), Some("実行中：a"));
        assert!(
            c009_task(&n(&["a", "b", "c"]), 5)
                .content
                .contains("ほか 2 件")
        );
        assert!(!c009_task(&[], 9).content.contains("ほか"));
    }

    #[test]
    fn ms11_terminal_ids_do_not_collide() {
        assert_eq!(BTN_TERM_CLOSE, 131);
        assert_eq!(BTN_TERM_CLOSE_LABEL, "閉じる(&C)");
        assert_eq!((TERM_CLOSE_TAG, TERM_ERROR_TAG), (16, 17));
        let existing = [
            BTN_SAVE_CLOSE,
            BTN_DISCARD_CLOSE,
            BTN_CANCEL,
            BTN_OVERWRITE,
            BTN_OK,
            BTN_RECYCLE,
            BTN_DELETE_PERMANENT,
            BTN_RESTORE,
            BTN_DISCARD_RESTORE,
        ];
        assert!(!existing.contains(&BTN_TERM_CLOSE));
        assert_eq!(TERM_MENU_COPY, (1, "コピー(C)", 'C'));
        assert_eq!(TERM_MENU_PASTE, (2, "貼り付け(P)", 'P'));
    }

    fn rows(n: usize) -> Vec<(String, Option<String>)> {
        (0..n)
            .map(|i| (format!("f{i}.txt"), Some(format!("d{i}"))))
            .collect()
    }

    #[test]
    fn ms12_exit_unsaved_lines() {
        assert_eq!(exit_unsaved_lines(&[]), "");
        assert_eq!(exit_unsaved_lines(&rows(1)), "f0.txt — d0");
        let ten = exit_unsaved_lines(&rows(10));
        assert_eq!(ten.lines().count(), 10);
        assert!(!ten.contains("ほか"));
        let eleven = exit_unsaved_lines(&rows(11));
        assert_eq!(eleven.lines().count(), 11);
        assert_eq!(eleven.lines().last(), Some("ほか 1 件"));
        assert_eq!(
            exit_unsaved_lines(&rows(12)).lines().last(),
            Some("ほか 2 件")
        );
        // 新規タブ（親なし）は名前のみ。
        assert_eq!(
            exit_unsaved_lines(&[("無題-1".to_string(), None)]),
            "無題-1"
        );
        // 改行・制御文字は 1 行に収まるようエスケープする。
        let evil = exit_unsaved_lines(&[("a\nb\u{202E}c".to_string(), Some("p\nq".to_string()))]);
        assert_eq!(evil.lines().count(), 1);
        assert!(!evil.contains('\u{202E}'));
    }

    #[test]
    fn ms13_c001_task() {
        let t = c001_task(&rows(2));
        assert_eq!(t.title, PRODUCT_NAME);
        assert_eq!(
            t.main,
            "保存されていない変更があります。終了する前に保存しますか？"
        );
        assert_eq!(t.content, "f0.txt — d0\nf1.txt — d1");
        assert_eq!(
            t.buttons,
            vec![
                (BTN_SAVE_EXIT, "保存して終了(&S)".to_string()),
                (BTN_DISCARD_EXIT, "保存せずに終了(&N)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ]
        );
        assert_eq!(t.default, BTN_SAVE_EXIT);
        assert_eq!(t.on_cancel, Some(BTN_CANCEL));
    }

    #[test]
    fn ms14_c002_task() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let t = c002_task(&[], 0);
        assert_eq!(t.main, "ターミナルでコマンドが実行中です。");
        assert_eq!(t.content, C002_SUB);
        assert_eq!(
            t.buttons,
            vec![
                (BTN_EXIT, "終了する(&E)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ]
        );
        assert_eq!((t.default, t.on_cancel), (BTN_CANCEL, Some(BTN_CANCEL)));
        let t3 = c002_task(&n(&["a", "b", "c"]), 3);
        assert_eq!(
            t3.content,
            "終了すると実行中のコマンドも終了します。\n実行中：a、b、c"
        );
        let t4 = c002_task(&n(&["a", "b", "c"]), 4);
        assert!(t4.content.contains("ほか 1 件"));
        assert_eq!(t4.default, BTN_CANCEL);
    }

    #[test]
    fn ms15_exit_ids_do_not_collide() {
        assert_eq!((EXIT_UNSAVED_TAG, EXIT_RUNNING_TAG), (19, 20));
        assert_eq!((BTN_SAVE_EXIT, BTN_DISCARD_EXIT, BTN_EXIT), (141, 142, 143));
        let existing = [
            BTN_SAVE_CLOSE,
            BTN_DISCARD_CLOSE,
            BTN_CANCEL,
            BTN_OVERWRITE,
            BTN_OK,
            BTN_RECYCLE,
            BTN_DELETE_PERMANENT,
            BTN_RESTORE,
            BTN_DISCARD_RESTORE,
            BTN_TERM_CLOSE,
        ];
        for b in [BTN_SAVE_EXIT, BTN_DISCARD_EXIT, BTN_EXIT] {
            assert!(!existing.contains(&b));
        }
        let tags = [TERM_CLOSE_TAG, TERM_ERROR_TAG, SETTINGS_TAG];
        assert!(!tags.contains(&EXIT_UNSAVED_TAG));
        assert!(!tags.contains(&EXIT_RUNNING_TAG));
    }

    #[test]
    fn git_notices_match_design() {
        assert_eq!(NOTICE_I401, "I-401");
        assert_eq!(
            I401_TEXT,
            "Git が見つからないため、Git の状態を表示できません。"
        );
        assert_eq!(NOTICE_I402, "I-402");
        assert_eq!(I402_TEXT, "このファイルに変更箇所はありません。");
        assert_eq!(NOTICE_I403, "I-403");
        assert_eq!(
            I403_TEXT,
            "設定（git.status）で Git の状態表示が無効になっています。"
        );
        assert_eq!(NOTICE_I404, "I-404");
        assert_eq!(
            I404_TEXT,
            "開いているフォルダは Git リポジトリではありません。"
        );
    }

    #[test]
    fn c011_discard_confirm_defaults_to_cancel_and_handles_dirty() {
        let clean = c011_task("main.rs", false);
        assert_eq!(clean.icon, TaskIcon::Warning);
        assert_eq!(clean.title, PRODUCT_NAME);
        assert_eq!(clean.main, "「main.rs」の変更を破棄しますか？");
        assert_eq!(clean.content, "変更は HEAD の状態に戻り、元に戻せません。");
        assert_eq!(clean.expanded, None);
        assert_eq!(
            clean.buttons,
            vec![
                (BTN_GIT_DISCARD, "変更を破棄(&D)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ]
        );
        assert_eq!(clean.default, BTN_CANCEL);
        assert_eq!(clean.on_cancel, Some(BTN_CANCEL));

        let dirty = c011_task("main.rs", true);
        assert_eq!(dirty.icon, TaskIcon::Warning);
        assert_eq!(dirty.main, "「main.rs」の変更を破棄しますか？");
        assert_eq!(
            dirty.content,
            "変更は HEAD の状態に戻り、元に戻せません。\n保存されていない編集も失われます。"
        );
        assert_eq!(dirty.default, BTN_CANCEL);
        assert_eq!(dirty.on_cancel, Some(BTN_CANCEL));

        // 制御文字・BiDi はエスケープする（原則 V）。
        let evil = c011_task("a\u{202E}b.rs", false);
        assert!(!evil.main.contains('\u{202E}'));
        assert!(evil.main.contains(r"a\u{202E}b.rs"));

        // パネル「変更」セクション用（作業ツリーのみ破棄・ステージ済み保持：A-001）
        let wt = c011_worktree_task("main.rs", false);
        assert_eq!(wt.icon, TaskIcon::Warning);
        assert_eq!(wt.default, BTN_CANCEL);
        assert_eq!(wt.on_cancel, Some(BTN_CANCEL));
        assert_eq!(wt.content, C011_SUB_WORKTREE);
        let wt_dirty = c011_worktree_task("main.rs", true);
        assert_eq!(
            wt_dirty.content,
            format!("{C011_SUB_WORKTREE}\n{C011_SUB_DIRTY}")
        );
    }

    #[test]
    fn e403_discard_error_layout() {
        let t = e403_task("main.rs");
        assert_eq!(t.icon, TaskIcon::Error);
        assert_eq!(t.title, PRODUCT_NAME);
        assert_eq!(t.main, "「main.rs」の変更を破棄できませんでした。");
        assert_eq!(
            t.content,
            "Git の実行に失敗したか、タイムアウトしました。ファイルの状態を確認してください。"
        );
        assert_eq!(t.expanded.as_deref(), Some("コード: E-403"));
        assert_eq!(t.buttons, vec![(BTN_OK, "OK".to_string())]);
        assert_eq!((t.default, t.on_cancel), (BTN_OK, Some(BTN_OK)));

        let evil = e403_task("a\u{202E}b.rs");
        assert!(!evil.main.contains('\u{202E}'));
        assert!(evil.main.contains(r"a\u{202E}b.rs"));
    }

    #[test]
    fn git_unit22_notices_and_ids_match_design() {
        assert_eq!((GIT_DISCARD_CONFIRM_TAG, GIT_DISCARD_ERROR_TAG), (22, 23));
        assert_eq!(BTN_GIT_DISCARD, 151);
        assert_eq!(BTN_GIT_DISCARD_LABEL, "変更を破棄(&D)");

        let existing_buttons = [
            BTN_SAVE_CLOSE,
            BTN_DISCARD_CLOSE,
            BTN_CANCEL,
            BTN_OVERWRITE,
            BTN_OK,
            BTN_RECYCLE,
            BTN_DELETE_PERMANENT,
            BTN_RESTORE,
            BTN_DISCARD_RESTORE,
            BTN_TERM_CLOSE,
            BTN_SAVE_EXIT,
            BTN_DISCARD_EXIT,
            BTN_EXIT,
        ];
        assert!(!existing_buttons.contains(&BTN_GIT_DISCARD));

        let existing_tags = [
            TERM_CLOSE_TAG,
            TERM_ERROR_TAG,
            SETTINGS_TAG,
            EXIT_UNSAVED_TAG,
            EXIT_RUNNING_TAG,
            LAUNCH_ERROR_TAG,
        ];
        assert!(!existing_tags.contains(&GIT_DISCARD_CONFIRM_TAG));
        assert!(!existing_tags.contains(&GIT_DISCARD_ERROR_TAG));
        assert_ne!(GIT_DISCARD_CONFIRM_TAG, GIT_DISCARD_ERROR_TAG);

        assert_eq!(NOTICE_I405, "I-405");
        assert_eq!(I405_TEXT, "このファイルに HEAD との差分はありません。");
        assert_eq!(NOTICE_I406, "I-406");
        assert_eq!(
            I406_TEXT,
            "保存済みの内容と HEAD の差分を表示しています（未保存の変更は含まれません）。"
        );
        assert_eq!(NOTICE_I407, "I-407");
        assert_eq!(
            I407_TEXT,
            "バイナリファイルまたは大容量ファイルのため差分を表示できません。"
        );
        assert_eq!(NOTICE_I408, "I-408");
        assert_eq!(I408_TEXT, "このファイルにコンフリクトはありません。");
        assert_eq!(NOTICE_I409, "I-409");
        assert_eq!(
            I409_TEXT,
            "コンフリクト箇所の中にカーソルを置いてから実行してください。"
        );
        assert_eq!(NOTICE_I410, "I-410");
        assert_eq!(
            I410_TEXT,
            "このファイルは変更破棄の対象外です（HEAD に存在する追跡済み変更ファイルのみ破棄できます）。"
        );
        assert_eq!(NOTICE_I411, "I-411");
        assert_eq!(i411("main.rs"), "「main.rs」の変更を破棄しました。");
        assert!(!i411("a\u{202E}b.rs").contains('\u{202E}'));
        assert_eq!(NOTICE_I412, "I-412");
        assert_eq!(
            I412_TEXT,
            "差分を取得できませんでした（タイムアウトまたはエラー）。"
        );
        assert_eq!(NOTICE_I413, "I-413");
        assert_eq!(
            I413_TEXT,
            "このファイルは差分表示の対象外です（Git 管理下の追跡済みファイルを開いてください）。"
        );
    }

    #[test]
    fn e404_e405_e406_error_tasks_and_tags_match_design() {
        assert_eq!(
            (
                GIT_COMMIT_ERROR_TAG,
                GIT_BRANCH_ERROR_TAG,
                GIT_STAGE_ERROR_TAG
            ),
            (24, 25, 26)
        );
        let existing_tags = [
            TERM_CLOSE_TAG,
            TERM_ERROR_TAG,
            SETTINGS_TAG,
            EXIT_UNSAVED_TAG,
            EXIT_RUNNING_TAG,
            LAUNCH_ERROR_TAG,
            GIT_DISCARD_CONFIRM_TAG,
            GIT_DISCARD_ERROR_TAG,
        ];
        for tag in [
            GIT_COMMIT_ERROR_TAG,
            GIT_BRANCH_ERROR_TAG,
            GIT_STAGE_ERROR_TAG,
        ] {
            assert!(!existing_tags.contains(&tag), "tag {tag} collided");
        }

        let cases = [
            (
                e404_task(GIT_ERR_IDENTITY),
                "コミットを作成できませんでした。",
                GIT_ERR_IDENTITY,
                "コード: E-404",
            ),
            (
                e405_task(GIT_ERR_CHECKOUT_CONFLICT),
                "ブランチを切り替え／作成できませんでした。",
                GIT_ERR_CHECKOUT_CONFLICT,
                "コード: E-405",
            ),
            (
                e406_task(GIT_ERR_INDEX_LOCKED),
                "変更のステージ／アンステージに失敗しました。",
                GIT_ERR_INDEX_LOCKED,
                "コード: E-406",
            ),
        ];
        for (t, main, content, code) in cases {
            assert_eq!(t.icon, TaskIcon::Error);
            assert_eq!(t.title, PRODUCT_NAME);
            assert_eq!(t.main, main);
            assert_eq!(t.content, content);
            assert_eq!(t.expanded.as_deref(), Some(code));
            assert_eq!(t.buttons, vec![(BTN_OK, "OK".to_string())]);
            assert_eq!((t.default, t.on_cancel), (BTN_OK, Some(BTN_OK)));
        }
        assert_eq!(GIT_ERR_BRANCH_EXISTS, "同名のブランチが既に存在します。");
        assert_eq!(
            GIT_ERR_TIMEOUT,
            "Git コマンドの実行がタイムアウトしました。"
        );
        assert_eq!(
            GIT_ERR_GENERIC,
            "Git コマンドの実行に失敗しました。リポジトリの状態を確認してください。"
        );
    }

    #[test]
    fn git_unit23_notices_labels_and_sanitization_match_design() {
        assert_eq!(NOTICE_I414, "I-414");
        assert_eq!(I414_TEXT, "コミットメッセージを入力してください。");
        assert_eq!(NOTICE_I415, "I-415");
        assert_eq!(
            I415_TEXT,
            "ステージ済みの変更がありません。先に変更をステージしてください。"
        );
        assert_eq!(NOTICE_I416, "I-416");
        assert_eq!(
            I416_TEXT,
            "未解決のコンフリクトがあるためコミットできません。"
        );
        assert_eq!(NOTICE_I417, "I-417");
        assert_eq!(I417_TEXT, "コミットを作成しました。");
        assert_eq!(NOTICE_I418, "I-418");
        assert_eq!(i418("main"), "ブランチ「main」へ切り替えました。");
        assert_eq!(NOTICE_I419, "I-419");
        assert_eq!(
            i419("feat/sc"),
            "新しいブランチ「feat/sc」を作成して切り替えました。"
        );
        assert_eq!(NOTICE_I420, "I-420");
        assert_eq!(
            I420_TEXT,
            "このファイルはステージ／アンステージの対象外です。"
        );
        assert_eq!(NOTICE_I421, "I-421");
        assert_eq!(
            I421_TEXT,
            "現在別の Git 操作を実行中です。完了までお待ちください。"
        );
        assert_eq!(NOTICE_I422, "I-422");
        assert_eq!(I422_TEXT, "対象の変更はありません。");

        // 制御文字・BiDi の無害化（原則 V）
        let evil = "feat/\u{202E}bad\nname";
        for s in [i418(evil), i419(evil), bp_create_label(evil)] {
            assert!(!s.contains('\u{202E}'), "{s}");
            assert!(!s.contains('\n'), "{s}");
            assert!(s.contains(r"\u{202E}"), "{s}");
        }

        assert_eq!(SC_HEADING, "ソース管理");
        assert_eq!(SC_COMMIT_PLACEHOLDER, "コミットメッセージ (Ctrl+Enter)");
        assert_eq!(SC_COMMIT_BTN, "コミット");
        assert_eq!(sc_commit_btn_count(3), "コミット (3)");
        assert_eq!(SC_SEC_CONFLICTS, "マージの変更");
        assert_eq!(SC_SEC_STAGED, "ステージ済みの変更");
        assert_eq!(SC_SEC_CHANGES, "変更");
        assert_eq!(SC_EMPTY_NO_WS, "フォルダが開かれていません");
        assert_eq!(SC_EMPTY_NOT_REPO, "Git リポジトリではありません");
        assert_eq!(SC_EMPTY_NOT_INSTALLED, "Git が見つかりません");
        assert_eq!(SC_EMPTY_DISABLED, "設定で Git 連携が無効です");
        assert_eq!(SC_EMPTY_CLEAN, "変更はありません");

        assert_eq!(BP_PLACEHOLDER, "ブランチ名で絞り込み、または新規作成…");
        assert_eq!(BP_LOADING, "ブランチ一覧を読み込み中…");
        assert_eq!(
            BP_EMPTY,
            "ローカルブランチがありません。名前を入力して作成できます"
        );
        assert_eq!(BP_NO_MATCH, "一致するブランチはありません");
        assert_eq!(
            BP_INVALID_NAME,
            "無効なブランチ名です（空白・先頭 -・..・.lock 等は使えません）"
        );
        assert_eq!(
            bp_create_label("feat/x"),
            "＋ 新しいブランチ「feat/x」を作成して切替"
        );

        let sc_menu = [
            SC_MENU_DIFF,
            SC_MENU_OPEN,
            SC_MENU_STAGE,
            SC_MENU_UNSTAGE,
            SC_MENU_DISCARD,
        ];
        let mut accesses = Vec::new();
        for (i, (id, label, access)) in sc_menu.into_iter().enumerate() {
            assert_eq!(id as usize, i + 1);
            assert!(label.contains(&format!("({access})")), "{label}");
            assert!(!accesses.contains(&access), "重複: {access}");
            accesses.push(access);
        }
    }

    #[test]
    fn git_unit24_c012_e407_e408_and_ids_match_design() {
        assert_eq!(
            (
                GIT_REMOTE_ERROR_TAG,
                GIT_STASH_CONFIRM_TAG,
                GIT_STASH_ERROR_TAG
            ),
            (27, 28, 29)
        );
        assert_eq!(BTN_GIT_STASH_DROP, 152);
        assert_eq!(BTN_GIT_STASH_DROP_LABEL, "削除する(&D)");

        let existing_buttons = [
            BTN_SAVE_CLOSE,
            BTN_DISCARD_CLOSE,
            BTN_CANCEL,
            BTN_OVERWRITE,
            BTN_OK,
            BTN_RECYCLE,
            BTN_DELETE_PERMANENT,
            BTN_RESTORE,
            BTN_DISCARD_RESTORE,
            BTN_TERM_CLOSE,
            BTN_SAVE_EXIT,
            BTN_DISCARD_EXIT,
            BTN_EXIT,
            BTN_GIT_DISCARD,
        ];
        assert!(!existing_buttons.contains(&BTN_GIT_STASH_DROP));

        let existing_tags = [
            TERM_CLOSE_TAG,
            TERM_ERROR_TAG,
            SETTINGS_TAG,
            EXIT_UNSAVED_TAG,
            EXIT_RUNNING_TAG,
            LAUNCH_ERROR_TAG,
            GIT_DISCARD_CONFIRM_TAG,
            GIT_DISCARD_ERROR_TAG,
            GIT_COMMIT_ERROR_TAG,
            GIT_BRANCH_ERROR_TAG,
            GIT_STAGE_ERROR_TAG,
        ];
        for tag in [
            GIT_REMOTE_ERROR_TAG,
            GIT_STASH_CONFIRM_TAG,
            GIT_STASH_ERROR_TAG,
        ] {
            assert!(!existing_tags.contains(&tag), "tag {tag} collided");
        }

        // C-012：メッセージあり／空
        let with_msg = c012_stash_drop_task("stash@{0}", "WIP on main: abc1234");
        assert_eq!(with_msg.icon, TaskIcon::Warning);
        assert_eq!(with_msg.title, PRODUCT_NAME);
        assert_eq!(with_msg.main, "「stash@{0}」を削除しますか？");
        assert_eq!(
            with_msg.content,
            "この操作は元に戻せません。\nWIP on main: abc1234"
        );
        assert_eq!(with_msg.expanded, None);
        assert_eq!(
            with_msg.buttons,
            vec![
                (BTN_GIT_STASH_DROP, "削除する(&D)".to_string()),
                (BTN_CANCEL, "キャンセル".to_string()),
            ]
        );
        assert_eq!(
            (with_msg.default, with_msg.on_cancel),
            (BTN_CANCEL, Some(BTN_CANCEL))
        );

        let empty_msg = c012_stash_drop_task("stash@{1}", "");
        assert_eq!(empty_msg.main, "「stash@{1}」を削除しますか？");
        assert_eq!(empty_msg.content, "この操作は元に戻せません。");

        // E-407 / E-408
        let remote = e407_remote_task("プッシュ", GIT_ERR_NON_FAST_FORWARD);
        assert_eq!(remote.icon, TaskIcon::Error);
        assert_eq!(remote.title, PRODUCT_NAME);
        assert_eq!(remote.main, "リモートプッシュに失敗しました。");
        assert_eq!(remote.content, GIT_ERR_NON_FAST_FORWARD);
        assert_eq!(remote.expanded.as_deref(), Some("コード: E-407"));
        assert_eq!(remote.buttons, vec![(BTN_OK, "OK".to_string())]);
        assert_eq!((remote.default, remote.on_cancel), (BTN_OK, Some(BTN_OK)));

        let stash_err = e408_stash_task(GIT_ERR_STASH_CONFLICT);
        assert_eq!(stash_err.icon, TaskIcon::Error);
        assert_eq!(stash_err.title, PRODUCT_NAME);
        assert_eq!(stash_err.main, "Stash 操作に失敗しました。");
        assert_eq!(stash_err.content, GIT_ERR_STASH_CONFLICT);
        assert_eq!(stash_err.expanded.as_deref(), Some("コード: E-408"));
        assert_eq!(stash_err.buttons, vec![(BTN_OK, "OK".to_string())]);
        assert_eq!(
            (stash_err.default, stash_err.on_cancel),
            (BTN_OK, Some(BTN_OK))
        );

        // 制御文字・BiDi の無害化（原則 V）
        let evil = "stash\u{202E}bad\nline";
        let t = c012_stash_drop_task(evil, evil);
        assert!(!t.main.contains('\u{202E}') && !t.main.contains('\n'));
        assert!(t.main.contains(r"\u{202E}"));
        let second_line = t.content.split_once('\n').expect("2 行目").1;
        assert!(!second_line.contains('\u{202E}') && !second_line.contains('\n'));
        assert!(second_line.contains(r"\u{202E}"));

        let sp = sp_save_with_msg(evil);
        assert!(!sp.contains('\u{202E}') && !sp.contains('\n'));
        assert!(sp.contains(r"\u{202E}"));
    }

    #[test]
    fn git_unit24_notices_causes_and_stash_picker_texts_match_design() {
        assert_eq!(
            [
                NOTICE_I423,
                NOTICE_I424,
                NOTICE_I425,
                NOTICE_I426,
                NOTICE_I427,
                NOTICE_I428,
                NOTICE_I429,
                NOTICE_I430,
                NOTICE_I431,
                NOTICE_I432,
                NOTICE_I433,
                NOTICE_I434,
                NOTICE_I435,
            ],
            [
                "I-423", "I-424", "I-425", "I-426", "I-427", "I-428", "I-429", "I-430", "I-431",
                "I-432", "I-433", "I-434", "I-435",
            ]
        );
        assert_eq!(I423_FETCHING, "リモートからフェッチしています…");
        assert_eq!(I423_PULLING, "リモートからプルしています…");
        assert_eq!(I423_PUSHING, "リモートへプッシュしています…");
        assert_eq!(I424_TEXT, "リモートからフェッチしました。");
        assert_eq!(I425_TEXT, "リモートからプルしました。");
        assert_eq!(I426_TEXT, "リモートへプッシュしました。");
        assert_eq!(
            I427_TEXT,
            "切り離された HEAD 状態ではプル／プッシュできません。ブランチに切り替えてください。"
        );
        assert_eq!(I428_TEXT, "コミットが存在しないためプッシュできません。");
        assert_eq!(I429_TEXT, "現在の変更を Stash に保存しました。");
        assert_eq!(I430_TEXT, "Stash を適用しました。");
        assert_eq!(I431_TEXT, "Stash をポップしました。");
        assert_eq!(I432_TEXT, "Stash を削除しました。");
        assert_eq!(
            I433_TEXT,
            "このファイルの履歴はありません（コミット済みの追跡ファイルを開いてください）。"
        );
        assert_eq!(
            I434_TEXT,
            "このファイルの Blame を表示できません（コミット済みの追跡ファイルを開いてください）。"
        );
        assert_eq!(I435_TEXT, "この行にはコミット履歴がありません。");

        assert_eq!(
            GIT_ERR_NO_UPSTREAM,
            "現在のブランチに上流ブランチが設定されていません。ターミナルで上流ブランチを設定してから実行してください。"
        );
        assert_eq!(
            GIT_ERR_NO_REMOTE,
            "リモートリポジトリが設定されていません。"
        );
        assert_eq!(
            GIT_ERR_DIVERGED,
            "ローカルとリモートが分岐しているため早送りプルできません。ターミナルでマージまたはリベースしてください。"
        );
        assert_eq!(
            GIT_ERR_NON_FAST_FORWARD,
            "リモートに新しい変更があるためプッシュできません。先にプルしてから再実行してください。"
        );
        assert_eq!(
            GIT_ERR_AUTH_FAILED,
            "リモートの認証に失敗しました。ターミナルで認証設定（資格情報・SSH 鍵）を確認してください。"
        );
        assert_eq!(
            GIT_ERR_NETWORK,
            "リモートリポジトリへ接続できませんでした。ネットワーク接続とリモート設定を確認してください。"
        );
        assert_eq!(GIT_ERR_NOTHING_TO_STASH, "退避できる変更がありません。");
        assert_eq!(
            GIT_ERR_STASH_CONFLICT,
            "作業ツリーの変更と競合したため Stash を適用できませんでした。"
        );

        assert_eq!(
            SP_PLACEHOLDER,
            "Stash を絞り込み、または保存メッセージを入力…"
        );
        assert_eq!(SP_LOADING, "Stash 一覧を読み込み中…");
        assert_eq!(SP_EMPTY, "保存された Stash はありません");
        assert_eq!(SP_NO_MATCH, "一致する Stash はありません");
        assert_eq!(SP_SAVE_DEFAULT, "＋ 現在の変更を Stash に保存");
        assert_eq!(
            sp_save_with_msg("wip"),
            "＋ 現在の変更を Stash に保存：「wip」"
        );
        assert_eq!(
            SP_FOOTER_HINT,
            "Enter: 適用  Shift+Enter: ポップ  Del: 削除"
        );
    }
}
