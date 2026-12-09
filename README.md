# stemaria

SharePoint に変更ログを保存し、各クライアントの SQLite で確定済みの在庫を復元する Rust の試作です。

## 手元で試す

Rust を用意し、リポジトリのルートで実行します。新しい一時ディレクトリを使います。

```sh
store="$(mktemp -d)/store.db"
request="$(uuidgen)"
cargo run -- --local "$store" adjust "$request" desk 3
cargo run -- --local "$store" adjust "$request" desk 3
cargo run -- --local "$store" inventory
```

1 回目の `adjust` は `committed`、2 回目は `already committed` を返します。`inventory` の結果は `[["desk",3]]` です。負の差分を渡すと在庫を減らせます。在庫が負になる変更は拒否します。

`cargo test --locked` で、別クライアントによる先行更新、更新直前の切断、更新応答の消失を再現します。

## SharePoint で試す

1. 検証用の SharePoint ドキュメント ライブラリのルートに `stemaria-commits` フォルダーを作ります。
2. SharePoint リストに内部名が `StemariaHead` の単一行テキスト列を作ります。HEAD 用の項目を 1 件追加し、`StemariaHead` は空欄にします。
3. フォルダーとリスト項目を読み書きできる Microsoft Graph アクセストークンを `STEMARIA_GRAPH_TOKEN` に設定します。
4. サイト、ドキュメント ライブラリのドライブ、リスト、HEAD 項目の ID をそれぞれ `STEMARIA_SITE_ID`、`STEMARIA_DRIVE_ID`、`STEMARIA_LIST_ID`、`STEMARIA_ITEM_ID` に設定します。
5. `--local "$store"` を省いて同じ CLI コマンドを実行します。結果が不明なときはリクエスト ID と引数を変えずに再実行します。

## 確定と再試行

各変更ログは親コミットの ID と在庫差分を持ちます。CLI は HEAD が指す履歴を SQLite に適用して差分を検証し、新しいログをアップロードします。同名ログがある場合、アップロードは失敗します。次に HEAD を読み取ったときの ETag を `If-Match` に指定してリスト項目を更新します。HTTP 412 が返った場合は最新の HEAD から検証をやり直します。公開前に止まったログは HEAD からたどれないため、在庫に反映されません。確定後に応答が消えても、同じリクエスト ID の差分は一度だけ適用されます。

この試作では起動ごとに全履歴を再生します。SharePoint 実機の検証、スナップショット、孤立ログの回収、429 応答の自動再試行は今後の作業です。検証はそれぞれ専用のリスト項目と保存先を用意し、ログを編集しない信頼済みクライアントで行います。

- [Microsoft Graph のリスト項目の更新](https://learn.microsoft.com/en-us/graph/api/listitem-update?view=graph-rest-1.0)
- [Microsoft Graph のアップロード セッション](https://learn.microsoft.com/en-us/graph/api/driveitem-createuploadsession?view=graph-rest-1.0)

## 追記専用 SharePoint リストの検証

稼働中の台帳と分けて、空の検証用リスト `Stemaria Append Probe` を作ります。内部名 `ProbeRevision` の数値列を作り、必須と一意を有効にします。一意列にはインデックスが付きます。`Title` 列は残します。

リストの権限継承を止め、検証ユーザーには閲覧と項目の追加を許可し、編集と削除は付与しません。別グループ経由の編集権限も外してください。管理者の資格情報では権限制限を検証できません。

`STEMARIA_SITE_ID`、`STEMARIA_PROBE_LIST_ID`、検証ユーザーの委任された `STEMARIA_GRAPH_TOKEN` を実行環境に設定します。トークンには対象リストへの読み取りと追加ができる Graph 権限が必要です。

```sh
cargo run --locked --example sharepoint_append_probe
```

検証プログラムは同じ連番を並行で登録し、成功が1件で確定行も1件であることを確認します。その行への編集と削除がどちらも HTTP 403 になり、行が維持されることを確認します。競合した側は連番を進めれば追加できることも確認します。誤った権限設定で操作が成功しても、対象はプログラム自身がその実行で作った検証行に限ります。再実行は新しい空の検証リストで行います。

`cargo test --locked --test append_only` は連番とリクエスト ID の一意制約を SQLite でモデル化します。これは競合と再送の検証で、SharePoint の API や権限の実測には検証ユーザーによる上記コマンドの実行が必要です。

- [Microsoft Graph でリスト項目を作る](https://learn.microsoft.com/en-us/graph/api/listitem-create?view=graph-rest-1.0)
- [SharePoint の追加・編集・削除の権限](https://learn.microsoft.com/en-us/sharepoint/understanding-permission-levels)
