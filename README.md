# stemaria

SharePoint に変更ログを保存し、各クライアントの SQLite で確定済みの在庫を復元する Rust の試作です。

[顧客テナント導入手順案](docs/stemaria-onboarding.html) に、Microsoft Entra の承認、台帳の権限設定、Web と Teams での配布案をまとめています。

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
