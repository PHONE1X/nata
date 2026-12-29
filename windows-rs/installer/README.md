# Установщик Windows

`Nata-Windows-Setup-<версия>.exe` — обычный установщик для пользователя без прав администратора:
ставит `nata-windows.exe` в `%LOCALAPPDATA%\Programs\Nata`, создаёт ярлыки на рабочем столе и в меню «Пуск»,
добавляет запись «Программы и компоненты» и умеет удаляться (данные в `%APPDATA%\Nata` и `%LOCALAPPDATA%\Nata`
удаляются только по подтверждению). Модели и ONNX Runtime не входят в установщик: после первого запуска нажмите
в окне Nata «Установить и настроить всё локально: TinyASR + RUPunct Small (1 клик)» (нужен интернет).

Установщик не подписан сертификатом, поэтому SmartScreen может предупредить о неизвестном издателе —
выберите «Подробнее» → «Выполнить в любом случае».

## Сборка

На Windows (Rust MSVC + NSIS 3.x):

```powershell
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1 -Version 0.2.0
```

Готовый файл появится в `installer\dist\Nata-Windows-Setup-0.2.0.exe`.

Кросс-сборка на Linux (rustup target `x86_64-pc-windows-msvc`, `cargo-xwin`, `wine` и NSIS 3.x):

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo xwin build --release --locked --target x86_64-pc-windows-msvc
wine makensis.exe /DVERSION=0.2.0 /DROOT=... /DBIN=...\\target\\x86_64-pc-windows-msvc\\release /DOUTDIR=... installer/installer.nsi
```
