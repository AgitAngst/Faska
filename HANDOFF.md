---
type: Handoff
title: Состояние F3D UI
---

# Состояние F3D UI

Согласован [макет](docs/ui-guideline.md). Первый этап описан в
[OpenSpec](openspec/changes/add-model-viewer/proposal.md). Код приложения, сборка
и измерения появятся после отдельной команды на реализацию.

## Что известно

- В локальном SDK F3D 3.5.0 присутствуют C API и экспорт создания движка с внешним
  контекстом WGL. Наличие функции ещё не подтверждает совместимость с окном GPUI.
- В наборе Anvil `gpui-kit-v0.2.0` используется GPUI 0.3.0. На Windows штатный
  D3D11-рендерер этой версии не рисует внешние поверхности.
- Сначала проверить [встраивание и глубину точки](openspec/changes/add-model-viewer/design.md).
  Демонстрационные модели в макете не подтверждают работу libf3d или скорость.

## Проверка плана

Из корня проекта: `openspec validate add-model-viewer --strict` и
`openspec status --change add-model-viewer`. Готовность документов и выполнение
[задач разработки](openspec/changes/add-model-viewer/tasks.md) проверяются отдельно.
