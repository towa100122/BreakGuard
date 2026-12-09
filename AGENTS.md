# BreakGuardの開発

## 画面設計

- Windows標準のWinUI 3コントロールと標準テンプレートを可能な限り使う。標準コントロールで要件を満たせる場合は、独自コントロールやテンプレートを作らない。ドラッグで確定する緊急解除など標準操作にない機能だけを個別に実装する。

- Windows 11のデスクトップアプリとして、RustとネイティブWinUI 3を使う。メイン画面の背景にはMicaを使い、休憩前と中断中の予告は、画面中央で背景を透過し、文字だけを半透明にする。中断中の予告は入力を奪わない。休憩の延期は予告の文字または通知領域から操作できる。[Windowsのレイヤードウィンドウ](https://learn.microsoft.com/windows/win32/winmsg/window-features)
- Microsoft Storeの実画面を参考に、左の標準NavigationViewではタイマーと概要を上部、設定を下部に置く。コンパクト時は標準アイコンを表示し、ペインを開くとラベルも表示する。選択状態は標準テンプレートで示す。概要の日付切替はページ上部の中央にまとめ、前日・翌日ボタンと標準のCalendarDatePickerを使う。[ナビゲーション](https://learn.microsoft.com/windows/apps/design/controls/navigationview) · [日付と時刻のコントロール](https://learn.microsoft.com/windows/apps/develop/ui/controls/date-and-time)
- 休憩画面は黒い背景に白い文字・線・単色アイコンで構成する。緊急解除の確認だけカラーに戻す。解除用スライダーはトラックパッドなどで持ち手を右端までドラッグし、離すと確定する。単なるクリックや途中でのリリースでは解除しない。タッチ対象の高さと間隔を確保し、タッチが使えない場合の緊急解除ショートカットも維持する。[Windowsのタッチ操作ガイド](https://learn.microsoft.com/windows/apps/develop/input/touch-interactions)
- 休憩予告・休憩・一時中断のアイコンは形でも区別する。テーマの時刻指定はBreakGuardのウィンドウに適用する。

## 使用記録と動作確認

- 使用記録はローカルの日別ファイルに保存する。フォアグラウンドの実行ファイル名と使用秒数を扱い、ウィンドウタイトルや実行ファイルの絶対パスは記録しない。スタートアップの常駐時と、メイン画面を開いたあとで同じ記録を引き継ぐ。緊急再開と一時停止は実際に状態が変わったときだけ加算する。アプリアイコンは前面ウィンドウから取得し、画像だけをローカルに保存する。
- 変更後は cargo test --locked と cargo clippy --locked --all-targets -- -D warnings を実行する。モニターを用意できる場合は cargo test --locked overlay_client_area_matches_each_physical_monitor -- --ignored --nocapture も実行する。画面を確認できる環境では、左ナビと日付切替、中央の予告、白黒表示とトラックパッドでのドラッグを実機で見る。
