# BreakGuard

Windows 11用の休憩タイマー。RustとMicrosoftのWindows ReactorでWinUI 3の画面を構成している。メインウィンドウはWindowsのMicaを使う。設定はタイマー画面のヘッダー右端にある歯車から開く。設定のアイコンには単色のSegoe Fluent Iconsを使う。カラーアイコンの出典とライセンスは [assets/fluent](assets/fluent/) に記載している。

## ダウンロード

Windows 11 用。BreakGuard を起動する前に、使う EXE と同じアーキテクチャの Windows App Runtime 2（2.6.4 以降）をインストールする。

| アーキテクチャ | BreakGuard 2.5.1 | Windows App Runtime 2.7.2（Microsoft 公式） |
| --- | --- | --- |
| x64（Intel・AMD 搭載 PC） | [x64 版 EXE](https://github.com/towa100122/BreakGuard/releases/download/v2.5.1/BreakGuard_2.5.1_x64.exe) | [x64 インストーラー](https://aka.ms/windowsappsdk/2.7/2.7.2/windowsappruntimeinstall-x64.exe) |
| ARM64（Snapdragon 搭載 PC など） | [ARM64 版 EXE](https://github.com/towa100122/BreakGuard/releases/download/v2.5.1/BreakGuard_2.5.1_arm64.exe) | [ARM64 インストーラー](https://aka.ms/windowsappsdk/2.7/2.7.2/windowsappruntimeinstall-arm64.exe) |

[Microsoft Learn のランタイム配布一覧](https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/downloads#stable-release)

スタートアップには `breakguard.exe --background` を登録する。通知領域とタイマーが動き始め、画面を開くか休憩を予告する段階でWinUI 3を読み込む。ウィンドウを閉じると通知領域に常駐する。終了するには、通知領域でBreakGuardを右クリックして「終了」を選ぶ。休憩中に緊急で解除するには `Ctrl + Alt + Shift + F12` を押すか、別プロセスから `breakguard.exe --unlock` を実行する。`breakguard.exe --force-restore` で、終了後に残った明るさの状態も復元できる。

設定は従来と同じ `%LOCALAPPDATA%\BreakGuard\settings.json` を使う。明るさの変更にはWindowsのWMIで操作できる内蔵ディスプレイが1台必要。

## ビルドと起動

Rust 1.95以降、MSVCのC++ビルドツール、Windows SDKが必要。起動するPCには実行ファイルと同じアーキテクチャの **Microsoft Windows App Runtime 2（2.6.4以降）** が必要。Surface Laptop 7ではARM64版を使う。

リポジトリのルートで実行する。

```powershell
cargo test --locked
cargo build --locked --release
.\target\release\breakguard.exe
```

出力先は `target/release/breakguard.exe`。旧WinForms版を起動中なら、通知領域から先に終了する。

- [WindowsのMicaのデザインガイド](https://learn.microsoft.com/en-us/windows/apps/design/style/mica)
- [Windowsの設定画面のデザインガイド](https://learn.microsoft.com/en-us/windows/apps/design/app-settings/guidelines-for-app-settings)
