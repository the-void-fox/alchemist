{ lib }:

rec {
  # Категории необязательны: публичный флейк не утверждает, что они установлены.
  category = description: lib.mkEnableOption description;

  # Внутри включённой категории отдельные программы по умолчанию включены.
  item = description: lib.mkEnableOption description // { default = true; };

  # Для тяжёлых, сетевых или потенциально нежелательных функций — явный opt-in.
  optional = description: lib.mkEnableOption description;

  items = descriptions: lib.mapAttrs (_: description: { enable = item description; }) descriptions;

  enabled = cfg: name: cfg.enable && cfg.${name}.enable;

  packages = cfg: values:
    lib.concatLists (
      lib.mapAttrsToList (name: package: lib.optional (enabled cfg name) package) values
    );
}
