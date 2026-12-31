# Установщик ДиктоКлик 0.3.0

На Windows x64 в Developer PowerShell (Rust MSVC, Windows SDK с rc.exe, NSIS 3.x) из `windows-rs` выполните `powershell -File installer\build-installer.ps1`. Скрипт загружает проверенные модели и собирает `installer\dist\DiktoClick-Setup-0.3.0.exe` с функцией `bundled`. Для кросс-сборки MSVC нужен llvm-rc.

Прежние пути `%LOCALAPPDATA%\Programs\Nata`, профиль, ключи реестра и `nata-windows.exe` обеспечивают обновление поверх старых версий. Новые ярлыки — «ДиктоКлик». Удаление пользовательских данных требует отдельного подтверждения.
