---
type: Roadmap
title: Faska — план разработки
---

# Faska

Просмотрщик локальных 3D-моделей на Rust с интерфейсом Anvil и рендерингом F3D.
Главный сценарий: открыть модель, рассмотреть деталь, закрепить ракурс и перейти
к соседней версии файла. Исходные файлы остаются без изменений.

Семь этапов и переименование в Faska [архивированы](openspec/changes/archive/).
Их требования собраны в [основных спецификациях](openspec/specs/).
В 0.6.0 добавлен [переход от отчёта к модели](#шестой-этап--показать-ошибки-на-модели-версия-060).
В 0.7.0 добавлена [проверка моделей в папке](#седьмой-этап--проверка-моделей-в-папке-версия-070).
Для 0.8.0 предложено [сравнение проверок папки](#восьмой-этап--сравнение-проверок-папки-версия-080).

## Первый этап — «Просмотр», версия 0.1.0

Изменение OpenSpec: [`add-model-viewer`](openspec/changes/archive/2026-12-29-add-model-viewer/proposal.md).
Требования: [просмотр](openspec/specs/model-viewing/spec.md) и [камера](openspec/specs/camera-navigation/spec.md).
[F3D UI 0.1.0.2](https://github.com/AgitAngst/Faska/releases/tag/v0.1.0) проверена на рабочем окне, замеры выполнены.
Непроверенные случаи перечислены в [HANDOFF.md](HANDOFF.md).

1. Проверить на Windows x64 встраивание F3D в окно Anvil, ввод поверх сцены и выбор
   видимой точки при перекрытии деталей. Если проверка не прошла, пересмотреть
   техническое решение до разработки остальных элементов.
2. Реализовать открытие и перелистывание моделей, управление камерой и справку.
3. Проверить сценарии на реальных файлах, измерить время до первого кадра,
   плавность вращения и число перерисовок в покое.

**Документы этапа:** [просмотр](openspec/changes/archive/2026-12-29-add-model-viewer/specs/model-viewing/spec.md),
[камера](openspec/changes/archive/2026-12-29-add-model-viewer/specs/camera-navigation/spec.md),
[архитектура и методика измерений](openspec/changes/archive/2026-12-29-add-model-viewer/design.md),
[задачи](openspec/changes/archive/2026-12-29-add-model-viewer/tasks.md).

## Второй этап — «Папка», версия 0.2.0

Изменение OpenSpec: [`add-folder-mode`](openspec/changes/archive/2026-12-29-add-folder-mode/proposal.md).
Сборка [F3D UI 0.2.0.4](https://github.com/AgitAngst/Faska/releases/tag/v0.2.0). Требования перенесены в спецификации
[папки](openspec/specs/folder-browsing/spec.md) и [просмотра](openspec/specs/model-viewing/spec.md).

1. Режим «Папка»: сетка поддерживаемых моделей с миниатюрами, именами и размерами.
2. Поиск по имени или расширению, выбор стрелками, открытие в «Просмотр».
3. Скрываемая лента миниатюр в просмотре, единое выделение с папкой.

Миниатюры строит отдельный поток со своим движком F3D. Вызовы обоих движков
сериализованы: кадр просмотра может ждать окончания текущей миниатюры.

## Третий этап — «Осмотр», версия 0.3.0

Изменение OpenSpec: [`add-inspect-mode`](openspec/changes/archive/2026-12-29-add-inspect-mode/proposal.md).
Требования: [осмотр](openspec/specs/model-inspection/spec.md),
[камера](openspec/specs/camera-navigation/spec.md), [окно](openspec/specs/model-viewing/spec.md).
Сборка [F3D UI 0.3.0.6](https://github.com/AgitAngst/Faska/releases/tag/v0.3.0) проверена на рабочем окне.
Ограничения — в [HANDOFF.md](HANDOFF.md).

1. Вкладка «Осмотр» с управляемой сценой и панелью справа на месте куба.
2. Выбор «Как в файле» / «Глина», рёбра, сетка пола и яркость света. Пояснения по кнопкам ⓘ.
3. Имя, формат, размер и путь показанной модели. Раздельный сброс камеры и настроек осмотра.
4. Сохранение ракурса и истории камеры при смене материала, в том числе при повторном чтении файла.

### Публичная версия 0.3.1 — Faska

Изменение OpenSpec: [`rename-to-faska`](openspec/changes/archive/2026-12-29-rename-to-faska/proposal.md).
С [0.3.1](https://github.com/AgitAngst/Faska/releases/tag/v0.3.1) пакет называется `faska`, приложение — `faska.exe`.
[Название Faska](openspec/specs/model-viewing/spec.md#requirement-название-и-запуск-просмотрщика)
видно в шапке и заголовке на обоих языках. С [0.3.2](https://github.com/AgitAngst/Faska/releases/tag/v0.3.2) лицензия MIT входит
в [исходники и архив Windows](openspec/specs/distribution/spec.md).
Публичное описание, [README](README.md) и [история версий](CHANGELOG.md) — на английском.

## Четвёртый этап — «Сравнить» и инструменты, версия 0.4.0

Изменение OpenSpec: [`add-comparison-tools`](openspec/changes/archive/2026-12-29-add-comparison-tools/proposal.md).
Выпущена [Faska 0.4.0.14](https://github.com/AgitAngst/Faska/releases/tag/v0.4.0).
Проверки — [задачи этапа](openspec/changes/archive/2026-12-29-add-comparison-tools/tasks.md) и [HANDOFF.md](HANDOFF.md).

1. [Пара A/B](openspec/specs/model-comparison/spec.md) в одном окне с общей камерой и историей.
   Версии можно поставить рядом, сравнить шторкой или показывать по очереди.
2. [Обновление после экспорта](openspec/specs/model-viewing/spec.md#requirement-повторное-чтение-после-экспорта)
   и по `F5`. При ошибке остаётся последняя показанная версия.
3. [Именованные закладки](openspec/specs/view-bookmarks/spec.md) файла и ракурса,
   поиск и восстановление после перезапуска.
4. [Снимок сцены или сравнения](openspec/specs/scene-capture/spec.md) в PNG
   и буфер Windows, включая прозрачный фон.
5. [Измерения](openspec/specs/model-measurement/spec.md): габариты геометрии
   и приблизительное расстояние между точками видимой поверхности.

## Пятый этап — игровые ресурсы, версия 0.5.0

Изменение OpenSpec: [`add-game-asset-review`](openspec/changes/archive/2026-12-29-add-game-asset-review/proposal.md).
Выпущена [Faska 0.5.0.22](https://github.com/AgitAngst/Faska/releases/tag/v0.5.0).
Проверены переход с 0.4.0.14 и открытие новых закладок в прежней версии.
Подробности — в [задачах этапа](openspec/changes/archive/2026-12-29-add-game-asset-review/tasks.md)
и [HANDOFF.md](HANDOFF.md). Ограничения читателей — в [таблице форматов](docs/guide/audit.md#форматы).

1. [Воспроизведение клипов](openspec/specs/animation-playback/spec.md), шкала с ключами,
   шаг, направление и повтор. Синхронизация A/B по фазе.
2. [Игровая проверка](openspec/specs/game-asset-audit/spec.md) для GLB/glTF, OBJ/MTL, STL, PLY и FBX.
   Сохраняемые лимиты, сравнение версий, неполные данные после ошибки и [отчёт в JSON](docs/guide/audit.md).
3. «Осмотр» → [«Поверхность»](openspec/specs/surface-diagnostics/spec.md): нормали,
   сетка и развёртка UV, альфа-канал и непрозрачность.
4. [Миниатюры всей папки](openspec/specs/folder-browsing/spec.md), дисковый кэш до 512 МиБ
   и избранное из разных каталогов.
5. [Проводник Windows](openspec/specs/explorer-integration/spec.md): выделение исходника и
   дополнительная команда для одной модели. [Как включить и снять команду](docs/guide/usage.md#проводник-windows).

## Шестой этап — «Показать ошибки на модели», версия 0.6.0

Изменение OpenSpec: [`add-finding-highlights`](openspec/changes/archive/2026-12-30-add-finding-highlights/proposal.md).
Выпущена [Faska 0.6.0.25](https://github.com/AgitAngst/Faska/releases/tag/v0.6.0).
[Техническое решение](openspec/changes/archive/2026-12-30-add-finding-highlights/design.md)
и [задачи с проверками](openspec/changes/archive/2026-12-30-add-finding-highlights/tasks.md).

1. Из [результатов игровой проверки](openspec/specs/game-asset-audit/spec.md#requirement-переход-от-результата-к-месту-на-модели)
   перейти к конкретной грани, ребру или паре с перекрытием UV на проверенной версии.
2. [Рассмотреть место](openspec/specs/surface-diagnostics/spec.md#requirement-выделение-конкретной-грани-или-ребра)
   на модели и развёртке, переключить пример или экземпляр сетки.
3. [Вернуться](openspec/specs/surface-diagnostics/spec.md#requirement-временный-ракурс-и-возврат-из-подсветки)
   к исходному ракурсу, раскладке сравнения и строке отчёта.

## Седьмой этап — «Проверка моделей в папке», версия 0.7.0

Изменение OpenSpec: [`add-folder-audit`](openspec/changes/archive/2026-12-31-add-folder-audit/proposal.md).
Выпущена [Faska 0.7.0.28](https://github.com/AgitAngst/Faska/releases/tag/v0.7.0).
[Техническое решение](openspec/changes/archive/2026-12-31-add-folder-audit/design.md)
и [задачи с проверками](openspec/changes/archive/2026-12-31-add-folder-audit/tasks.md).
[Управление](docs/guide/usage.md#проверка-папки) и [формат JSON](docs/guide/audit.md#json-сводки).

1. В [«Папке»](openspec/specs/folder-browsing/spec.md#requirement-выбор-моделей-для-проверки-в-папке)
   запустить проверку всех подходящих моделей текущего каталога или результатов поиска.
2. [Проверить модели](openspec/specs/folder-audit/spec.md)
   по одному профилю в фоне. Отобрать файлы с проблемами, при необходимости
   остановить проверку и сохранить готовую часть сводки в JSON.
3. Открыть [подробный отчёт](openspec/specs/game-asset-audit/spec.md#requirement-подробная-проверка-из-сводки-папки)
   выбранной модели, рассмотреть находку и вернуться к той же строке.
   После исправления перепроверить один файл.

## Восьмой этап — «Сравнение проверок папки», версия 0.8.0

Предложение OpenSpec: [`compare-folder-audits`](openspec/changes/compare-folder-audits/proposal.md).
[Техническое решение](openspec/changes/compare-folder-audits/design.md)
и [задачи с проверками](openspec/changes/compare-folder-audits/tasks.md).

1. Закрепить сводку перед исправлениями и [повторить проверку папки](openspec/changes/compare-folder-audits/specs/folder-browsing/spec.md)
   либо открыть прежнюю сводку из [JSON](openspec/changes/compare-folder-audits/specs/folder-audit/spec.md).
2. [Сравнить ошибки](openspec/changes/compare-folder-audits/specs/folder-audit-comparison/spec.md)
   по имени файла и коду правила. Отдельно увидеть новые, исправленные
   и оставшиеся ошибки, а также модели, для которых не хватает данных.
3. Открыть [отчёт текущей модели](openspec/changes/compare-folder-audits/specs/game-asset-audit/spec.md)
   и вернуться к выбранной строке изменений. После исправления обновить
   результат одной модели, сохранив исходную сводку.
