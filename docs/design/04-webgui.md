# 04. WebGUI 詳細設計

## 共通通知・重要ポートUI

`/settings` は共通通知チャネル設定と全体/機器別静観を提供する。重要ポート指定はデバイス詳細のインターフェース表で日英のON/OFF操作を提供し、`PUT /api/devices/{id}/interfaces/{if_index}/alert` に保存する。保存失敗は画面に明示し、成功したように表示を変更しない。手動または自動指定されたadmin=up / oper=downだけを赤く強調し、管理shutdownや通常の未使用downとは区別する。Enterpriseの非Adminではトグルを無効化し、サーバー側も権限を再検証する。

## 目的

WebGUI の画面構成、役割分担、主要操作を定義する。

## 画面一覧

### Dashboard

- 機器一覧
- 健全度
- recent alerts
- 登録解除

### Device Detail

- interface 一覧
- 帯域グラフ
- error/discard グラフ
- CPU グラフ
- hardware status

### Discovery

- CIDR 入力
- scan 実行
- 登録
- 手動追加導線

### Diagnostics

- SNMP 診断
- CPU candidates
- Hardware candidates
- Hardware sensors

### Settings

- polling interval
- SNMP設定画面へのリンク
- retention
- thresholds

`/settings` はセグメンテッドタブで設定カテゴリを分割する。タブ構成は、`監視・しきい値（Monitoring & Thresholds）`、`アラート・通知（Alerts & Notifications）`、Enterprise有効時の`予兆・光監視（Predictive & SFP）`、Enterprise有効時の`閉域網・セキュリティ（Air-Gap & Security）`、`システム・ライセンス（System & License）`である。機能フラグやライセンスに応じてEnterprise専用タブ・カードが存在しない場合はタブを表示しない。

- タブ切替はURLクエリまたはハッシュを保持する。`/settings?tab=notifications`、`/settings#notifications`、同様の`predictive`・`security`・`system`・`monitoring`ハッシュは該当タブを開く。
- 監視設定と通知設定は別保存APIである。監視設定のDirty状態では画面下部にスティッキー保存バーを表示し、変更リセットと設定保存を提供する。通知設定も専用の保存ボタンを提供し、テスト送信は保存とは別操作としてセカンダリボタンにする。
- タブごとに未保存変更がある場合はタブラベルにアンバードットを表示し、タブ切替時に変更を破棄しない。
- 通知チャネルはSlack、Teams、Syslog、汎用Webhook、SMTP。無効時はヘッダー行と有効/無効ステータスだけを表示し、有効時に詳細フィールドを展開する。カードヘッダーはチャネル名とステータスを左右に並べる。`notify_enabled` / `notify_disabled` を含む全表示文言は日英辞書を通し、初期ロード・言語切替・ON/OFF切替で同じ翻訳を使用する。
- メンテナンスミュートが有効な間は、どのタブでも設定画面上部に静観バナーを表示し、解除・設定タブへの導線を提供する。
- ライセンスカードとサポート診断バンドルは`システム・ライセンス`タブ専用とし、動的に追加される場合も同じタブパネルへマウントする。
- 閉域網隔離監視カードは再取得・リセット・保存の3アクションを持つ。再取得とリセットはアウトライン系、保存はプライマリボタンとする。おまかせセキュリティ管理は設定画面内でフォームやスコアを重複管理せず、専用画面への誘導カードとする。

監視設定の再読み込みは `/api/settings` の監視・しきい値・保持設定のみを対象とする。未保存の監視設定がある場合は確認し、取得中に入力が変わった場合や取得に失敗した場合は入力を保持する。他の設定カードは変更しない。

## 画面項目詳細

### Dashboard

- Summary cards
- device table
- recent alerts table
- unregister button

機器一覧の手動更新は登録機器と集計カードを再取得し、他のカードの取得完了は意味しない。ボタンは処理中と成功・失敗を示し、最終取得時刻は機器一覧の取得成功時のみ更新する。状態タブと検索・詳細フィルターは組み合わせ可能で、一括選択は表示中の機器に限定する。一括操作は機器選択中のみ表示する。

ダッシュボードと機器詳細の自動更新中のサークルは、動きの軽減設定が有効な場合も回転し、CSSアニメーションが停止した場合は回転を補助する。上部の進捗バーなど他のアニメーションは動きの軽減設定に従う。

### Device Detail

- title / status badge
- interface table
- bandwidth chart
- error chart
- CPU chart
- Hardware Status card
- alert history

SNMPプロファイルは機器属性の直下にコンパクトなバーとして表示する。定義元、sysObjectID、再取得・定義編集・診断への導線は常時表示し、適用仕様と編集の影響範囲は開閉できる詳細に格納する。未取得や再取得の失敗はバー内に表示する。

監視グラフの表示期間は履歴の取得範囲を指定する。各グラフの横軸は、選択されたデータの最初と最後の取得時刻に合わせる。データが1点の場合は取得時刻の前後30秒を表示し、点で示す。

### Alert History

既知の種別と重要度は表示言語に応じたラベルで表示し、未知の種別は元の値を表示する。検索とCSV出力では内部値を維持する。長い値はセル内で折り返し、狭い画面では表を横スクロールする。履歴が存在しない場合と条件に一致しない場合は区別し、条件の解除を提供する。履歴の削除は他の操作から分離し、確認ダイアログを経由する。

### Discovery

- CIDR input
- community input
- max hosts input
- scan progress
- result table
- manual add link

### Diagnostics

- target IP / community
- run diagnostics button
- progress indicator
- CPU candidates
- Hardware candidates
- Hardware sensors

機器詳細から開いた場合は対象IPを入力した画面を先に表示し、診断を自動開始して経過時間を表示する。診断結果の収集には機器の応答速度に応じた時間がかかる。

## 主要関数

- `page_dashboard`
- `page_device_detail`
- `page_discovery`
- `page_diagnostics`
- `api_summary`
- `api_devices`
- `api_device_detail`
- `api_scan_start`
- `api_scan_status`
- `api_register`
- `api_delete_device`

## UI の役割分担

- Dashboard: 一覧把握
- Detail: 日常監視
- Discovery: 追加作業
- Diagnostics: 根拠確認

## 図: 画面遷移

```text
Dashboard
 ├─ Device Detail
 ├─ Discovery
 ├─ Diagnostics
 └─ Settings
Discovery -> Register -> Dashboard
Diagnostics -> (no navigation, same page refresh)
Device Detail -> Dashboard
```

## 図: Web ルーティング

```text
GET  /                  -> page_dashboard
GET  /device/<ip>       -> page_device_detail
GET  /discovery         -> page_discovery
GET  /diagnostics       -> page_diagnostics
GET  /settings          -> page_settings
GET  /api/summary       -> api_summary
GET  /api/devices       -> api_devices
GET  /api/device/<ip>   -> api_device_detail
POST /api/discovery/...  -> api_scan_start / api_register
DELETE /api/device/<ip> -> api_delete_device
```

## UI 方針

- 情報量が多い画面はセクション分割する
- 監視に不要な詳細は Diagnostics に寄せる
- Detail は日常確認用に簡潔に保つ

## 表示責務

- Detail: 状態確認に必要な最小情報
- Diagnostics: OID / 候補 / 収集根拠
