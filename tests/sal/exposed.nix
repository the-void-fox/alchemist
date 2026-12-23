# Что прибавится в системе, если включить все переключатели раздела «Система».
# Дважды: из обычного примера и когда категории программ уже включены — тогда
# видно и то, что само включается вместе с категорией. Новая опасная программа
# меняет ответ, и проверка sal-nix падает.
{ lib, example }:

let
  knobs = builtins.filter (k: k.kind == "toggle") (
    builtins.fromJSON example.config.environment.etc."sal/system.json".text
  );
  categories = lib.genAttrs [ "ai" "dev" "files" "games" "media" "social" "tools" ] (_: {
    enable = lib.mkDefault true;
  });
  with' =
    on: modules:
    (example.extendModules {
      modules =
        modules
        ++ map (
          k: lib.setAttrByPath ([ "custom" ] ++ lib.splitString "." k.key) (lib.mkForce on)
        ) knobs;
    }).config;
  see =
    c:
    let
      firewall = c.networking.firewall;
      open = f: [
        f.allowedTCPPorts
        f.allowedUDPPorts
        f.allowedTCPPortRanges
        f.allowedUDPPortRanges
      ];
    in
    {
      ports = lib.concatLists (open firewall) ++ lib.concatMap (f: lib.concatLists (open f)) (
        builtins.attrValues firewall.interfaces
      );
      services = builtins.attrNames (lib.filterAttrs (_: s: s.enable) c.systemd.services);
      sockets = builtins.attrNames c.systemd.sockets;
      wrappers = builtins.attrNames c.security.wrappers;
    };
  added =
    modules:
    lib.zipAttrsWith (_: v: lib.subtractLists (builtins.head v) (lib.last v)) [
      (see (with' false modules))
      (see (with' true modules))
    ];
in
lib.zipAttrsWith (_: v: lib.unique (lib.concatLists v)) [
  (added [ ])
  (added [ { custom.apps = categories; } ])
]
