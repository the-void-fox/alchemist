{ lib }:

rec {
  # Категории необязательны: публичный флейк не утверждает, что они установлены.
  category = description: lib.mkEnableOption description;

  # Внутри включённой категории отдельные программы по умолчанию включены.
  item = description: lib.mkEnableOption description // { default = true; };

  # Для тяжёлых, сетевых или потенциально нежелательных функций — явный opt-in.
  optional = description: lib.mkEnableOption description;

  items = descriptions: lib.mapAttrs (_: description: { enable = item description; }) descriptions;

  # Ручки настроек (sal.system) из тех же объявлений, что и опции: каждый
  # enable внутри programs, путь — prefix.<программа>.enable. Имя и пояснение
  # берутся из описания («Имя (пояснение)»), names их поправляет. Список
  # статический: от config не зависит. Что открывает сеть или запускает
  # службу root, вызывающий убирает из programs.
  knobs =
    prefix: programs: names:
    let
      walk =
        path: set:
        lib.concatLists (
          lib.mapAttrsToList (
            name: value:
            if !(lib.isOption value) then
              walk (path ++ [ name ]) value
            else if name != "enable" then
              [ ]
            else
              let
                key = lib.concatStringsSep "." path;
                text = lib.removeSuffix "." (lib.removePrefix "Whether to enable " value.description);
                parts = builtins.match "(.*) \\((.*)\\)" text;
              in
              [
                (
                  {
                    option = "${prefix}.${key}.enable";
                    name = if parts == null then text else builtins.head parts;
                    help = if parts == null then "" else builtins.elemAt parts 1;
                    kind = "toggle";
                    fold = true;
                    needs = "${prefix}.enable";
                  }
                  // names.${key} or { }
                )
              ]
          ) set
        );
    in
    walk [ ] programs;

  enabled = cfg: name: cfg.enable && cfg.${name}.enable;

  packages = cfg: values:
    lib.concatLists (
      lib.mapAttrsToList (name: package: lib.optional (enabled cfg name) package) values
    );
}
