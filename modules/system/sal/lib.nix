# Соль на стороне Nix: прочитать файл значений программы, проверить, что в
# нём одни данные, и подмешать их в её settings ниже строк, написанных руками.
# Устройство — crates/sal/DESIGN.md.
{ lib }:

let
  # Выше умолчаний модулей (mkDefault — 1000, умолчание опции — 1500), ниже
  # строк конфига (100). Строка руками закрепляет ключ.
  priority = 900;

  # Путь без /nix/store/<хэш>-source/: «configuration.nix».
  relative =
    path:
    let
      inStore = builtins.match "/nix/store/[^/]+/(.*)" (toString path);
    in
    if inStore == null then toString path else builtins.head inStore;

  # Только данные: наборы, строки без ссылок на /nix/store, числа, true,
  # false, null, списки. Иначе — ошибка с файлом и ключом. Набор с ключом
  # _type система модулей прочла бы как mkForce или mkIf: его тоже нельзя.
  valid =
    file: key: value:
    let
      fail = why: throw "${file}, «${key}»: ${why}";
      at = name: if key == "" then name else "${key}.${name}";
    in
    if builtins.isAttrs value then
      if value ? _type then
        fail "ключ _type нельзя: так пишутся mkForce и mkIf"
      else
        builtins.all (name: valid file (at name) value.${name}) (builtins.attrNames value)
    else if builtins.isList value then
      builtins.all (valid file "${key}[]") value
    else if builtins.isString value then
      !(builtins.hasContext value) || fail "строка ссылается на /nix/store"
    else if builtins.isFunction value then
      fail "функции нельзя, только данные"
    else if builtins.isPath value then
      fail "пути нельзя, только данные"
    else
      true;
in
rec {
  inherit priority;

  # Значения программы из папки Соли; {} — если файла нет.
  read =
    dir: name:
    let
      file = "${dir}/${name}.nix";
      value = import file;
      where = "sal/${name}.nix";
    in
    if dir == null || !builtins.pathExists file then
      { }
    else if !(builtins.isAttrs value) then
      throw "${where}: файл должен быть набором { … }"
    else
      assert valid where "" value;
      value;

  # Приоритет — на каждый лист: стоящий на всём наборе, он проиграл бы
  # целиком первой же строке руками.
  layer = lib.mapAttrsRecursive (_: lib.mkOverride priority);

  # Модуль, который кладёт значения Соли в custom.<программа>.settings.
  module = name: moduleWith name [ ];

  # То же для программы из частей со своими настройками: раздел из sections
  # идёт в custom.<программа>.<раздел>.settings, остальное — в общие.
  # _file — чтобы ошибки в значениях указывали на файл Соли.
  moduleWith =
    name: sections:
    { config, ... }:
    let
      values = config.custom.sal.values.${name} or { };
      part =
        section:
        let
          value = values.${section} or { };
        in
        if builtins.isAttrs value then
          value
        else
          throw "sal/${name}.nix, «${section}»: это раздел, а не значение: нужен набор { … }";
    in
    {
      _file = "sal/${name}.nix";
      config.custom.${name} = {
        settings = layer (removeAttrs values sections);
      }
      // lib.genAttrs sections (section: {
        settings = layer (part section);
      });
    };

  # Как nullOr, но и "" — это null: так «нет» пишут интерфейс и sal freeze.
  orNull = type: lib.types.coercedTo (lib.types.enum [ "" ]) (_: null) (lib.types.nullOr type);

  # Ручки модуля NixOS в настройках (раздел «Система»):
  #   imports = [ (sal.system "терминал" [ { option = "shell.theme"; name = …; kind = …; } ]) ];
  # option — опция под custom; kind, group и остальное — как у Knob плагинов
  # Alchemist (crates/alchemist-api). Выбор лежит в sal/system.nix под теми же
  # путями и действует после rebuild; что модуль умеет сразу — его дело.
  # У выбора и строки null опции — это "": в интерфейсе у него своя подпись,
  # а пустых значений ручки не понимают. Тип такой опции — orNull.
  # Защиту (USBGuard, Secure Boot, подписи модулей) сюда не выносить: файл
  # Соли пишет любая программа пользователя.
  system =
    group: knobs:
    { config, options, ... }:
    let
      values = config.custom.sal.values.system or { };
      path = knob: lib.splitString "." knob.option;
      nullable = knob: knob.kind ? choice || knob.kind == "text";
      show = knob: value: if value == null && nullable knob then "" else value;
      describe =
        knob:
        let
          option = lib.getAttrFromPath (path knob) options.custom;
          pinned = option.highestPrio < priority;
        in
        {
          inherit group;
          key = knob.option;
          help = "";
          default = show knob (option.default or null);
          config = if pinned then show knob option.value else null;
          active = show knob option.value;
          lock = if pinned then relative (builtins.head option.definitionsWithLocations).file else null;
        }
        // lib.optionalAttrs (knob ? needs) {
          needs-active = lib.getAttrFromPath (lib.splitString "." knob.needs) config.custom;
        }
        // removeAttrs knob [ "option" ];
    in
    {
      _file = "sal/system.nix";
      config.custom = lib.mkMerge (
        [ { sal.system = map describe knobs; } ]
        ++ map (
          knob:
          lib.setAttrByPath (path knob) (
            lib.mkIf (lib.hasAttrByPath (path knob) values) (
              lib.mkOverride priority (lib.getAttrFromPath (path knob) values)
            )
          )
        ) knobs
      );
    };

  # Закреплённое у программы из частей: общие settings и, под именем раздела,
  # settings частей — теми же путями, что в файле Соли (bar.position).
  # options — опции программы (options.custom.<программа>).
  locksWith =
    sections: options:
    locks options.settings
    // lib.filterAttrs (_: found: found != { }) (
      lib.genAttrs sections (section: locks options.${section}.settings)
    );

  # Закреплённое: листья settings, заданные с приоритетом выше Соли, и где
  # они заданы — { font.size = "configuration.nix:42"; }. У опции settings
  # умолчание должно быть пустым: свои умолчания модуль задаёт mkDefault.
  locks =
    option:
    let
      place =
        file: pos: if pos == null then relative file else "${relative pos.file}:${toString pos.line}";
      walk =
        file: pos: value:
        let
          type = value._type or null;
        in
        if type == "override" then
          (if value.priority < priority then walk file pos value.content else null)
        else if type == "if" then
          (if value.condition then walk file pos value.content else null)
        else if type == "merge" then
          merge (map (walk file pos) value.contents)
        else if type == "order" then
          walk file pos value.content
        else if builtins.isAttrs value && !(lib.isDerivation value) then
          let
            inner = lib.filterAttrs (_: found: found != null) (
              lib.mapAttrs (name: walk file (builtins.unsafeGetAttrPos name value)) value
            );
          in
          if inner == { } then null else inner
        else
          place file pos;
      merge =
        found:
        let
          sets = builtins.filter builtins.isAttrs found;
        in
        if sets == [ ] then null else lib.foldl' lib.recursiveUpdate { } sets;
      found = merge (map (def: walk def.file null def.value) option.definitionsWithLocations);
    in
    if found == null then { } else found;
}
