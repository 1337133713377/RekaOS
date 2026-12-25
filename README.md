# Reka

Un gestionnaire de fenêtres en tuiles pour Windows 10 et 11, dans l'esprit de
[niri](https://github.com/YaLTeR/niri) et [Hyprland](https://hypr.land).

![Quatre fenêtres en tuiles, la barre d'état et le lecteur de musique ouvert](assets/tiles.jpg)

| Lanceur | Vue d'ensemble |
| --- | --- |
| ![Le lanceur, où « pa » trouve Paint](assets/launcher.jpg) | ![Deux workspaces vus de loin, avec leurs fenêtres](assets/overview.jpg) |
| **Thèmes** | **Volume de chaque application** |
| ![Le sélecteur, avec un aperçu de chaque thème](assets/themes.jpg) | ![Le mixeur, ouvert depuis la barre](assets/mixer.jpg) |

- **Trois dispositions**, interchangeables à chaud sur chaque workspace :
  - `scrolling`, comme niri : des colonnes sur une bande horizontale infinie. Ouvrir
    une fenêtre ne redimensionne jamais les autres, la vue défile.
  - `dwindle`, comme Hyprland : chaque fenêtre coupe la précédente en deux.
  - `master` : une grande fenêtre, et les autres empilées à côté.
- **Workspaces** dynamiques, avec un nom si on veut, répartis sur les écrans. Débrancher un
  écran déplace les siens, le rebrancher les lui rend.
- **Clavier d'abord**, avec la touche Windows. Fonctionne en AZERTY.
- **Souris** : `Win` + clic déplace ou redimensionne une fenêtre depuis n'importe où, en
  montrant où elle ira. `Win` + molette change de workspace. En option, le focus suit la
  souris, la souris suit le focus, ou les deux.
- **Lanceur** (`Win+D`) d'applications, de fenêtres et d'actions, qui calcule aussi.
- **Scratchpad** (`Win+S`), comme sur Hyprland : un workspace à part, qui descend par-dessus
  les autres pour un terminal, des notes ou la musique, et repart dès qu'on va ailleurs.
- **Vue d'ensemble** (`Win+O`) : tous les workspaces de loin, avec leurs fenêtres en direct,
  à la souris ou au clavier.
- **Barre d'état** en haut de chaque écran, comme Waybar : workspaces avec les icônes de
  leurs fenêtres, titre, musique avec ses boutons, processeur, mémoire, réseau, volume,
  batterie, heure avec calendrier, bouton marche/arrêt.
- **Bordures** de l'épaisseur voulue, arrondies et en dégradé, y compris sur Windows 10.
- **Thèmes** : seize, plus deux tirés des couleurs du fond d'écran, à essayer en direct
  avec `Win+Ctrl+T`.
- **Animations**, y compris au changement de workspace, règles par application,
  configuration rechargée à chaque sauvegarde, pilotage en ligne de commande avec sortie
  JSON.
- **Aucune fenêtre perdue** : en quittant, tout reprend sa place d'origine. Même si Reka
  plante ou est tué, un processus de garde s'en charge.

## Installation

Téléchargez [`reka.exe`](https://github.com/1337133713377/RekaOS/releases/latest/download/reka.exe)
et double-cliquez dessus. Il n'y a rien d'autre à installer. Le programme n'est pas signé :
Windows peut afficher un avertissement au premier lancement, ou le bloquer si Smart App
Control est activé.

[`rekactl.exe`](https://github.com/1337133713377/RekaOS/releases/latest/download/rekactl.exe)
est facultatif : c'est la ligne de commande. Gardez-le dans le même dossier.

Pour compiler soi-même, avec [Rust](https://rustup.rs) : `cargo build --release`. Les deux
exécutables arrivent dans `target\release`.

**Pour quitter : `Win+Maj+E`**, ou `Quitter Reka` dans le menu de l'icône près de l'horloge.

Ce menu, qui s'ouvre aussi d'un clic droit sur les workspaces de la barre, permet de
modifier la configuration, de suspendre les raccourcis et de lancer Reka avec Windows.

## Raccourcis par défaut

`Win+F1` affiche ceux de votre configuration. Reka les montre aussi au premier lancement.

| Touches | Action |
| --- | --- |
| `Win+F1` | aide-mémoire des raccourcis |
| `Win+D` | lanceur |
| `Win+O` ou `Win+Tab` | vue d'ensemble |
| `Win+Entrée` | ouvrir Windows Terminal |
| `Win+Q` | fermer la fenêtre |
| `Win+flèches` | changer de fenêtre, ou d'écran au bord |
| `Win+Maj+flèches` | déplacer la fenêtre |
| `Win+Ctrl+flèches` | redimensionner |
| `Win+Maj+Début` / `Fin` | empiler dans la colonne voisine, ou en sortir |
| `Win+C` | largeur suivante : ⅓, ½, ⅔ |
| `Win+F` / `Win+Maj+F` | colonne en pleine largeur / plein écran |
| `Win+Ctrl+F` | élargir la colonne à la place libre |
| `Win+Maj+C` | centrer la colonne, ou la fenêtre flottante |
| `Win+T` | fenêtre flottante ou en tuile |
| `Win+Maj+T` | passer des tuiles aux fenêtres flottantes |
| `Win+Y` | changer de disposition |
| `Win+J` | changer le sens de la découpe (`dwindle`, `master`) |
| `Win+1` … `Win+0` | aller au workspace 1 … 10 |
| `Win+Maj+1` … | y envoyer la fenêtre |
| `Win+Page suivante` / `précédente` | workspace suivant / précédent |
| `Win+Retour arrière` | dernier workspace visité |
| `Win+S` | montrer ou cacher le scratchpad |
| `Win+Ctrl+S` | y ranger la fenêtre, ou l'en sortir |
| `Win+Ctrl+Maj+flèches` | envoyer la fenêtre sur un autre écran |
| `Win+M` | lecteur de musique |
| `Win+Ctrl+V` | volume de chaque application, choix de la sortie |
| `Win+Ctrl+T` | choisir un thème en l'essayant |
| `Win+B` | masquer ou afficher la barre |
| `Win+Maj+B` | masquer ou afficher la barre des tâches de Windows |
| `Win+Maj+P` | verrouiller, mettre en veille, redémarrer, éteindre |
| `Win+Échap` | suspendre les raccourcis (jeux), refaire pour les réactiver |

Et à la souris, le pointeur n'importe où sur une fenêtre :

| Souris | Action |
| --- | --- |
| `Win` + clic gauche | la déplacer, sur un autre écran ou, avec la molette, un autre workspace |
| `Win` + clic droit | la redimensionner par les bords les plus proches ; `Échap` annule |
| `Win` + clic molette | la rendre flottante, ou la remettre en tuile |
| `Win` + molette | changer de workspace |
| `Win+Maj` + molette | changer de colonne |

Les raccourcis Windows les plus utiles sont laissés libres : `Win+E`, `R`, `V`, `I`, `X`,
`L`, `Espace`, `Maj+S`… La recherche de Windows s'ouvre toujours avec la touche `Win` seule.

## Lanceur

`Win+D`, puis quelques lettres de ce que vous cherchez, dans le désordre et sans accents :
`vsc` trouve Visual Studio Code. Ce que vous ouvrez le plus souvent remonte en tête.

| Tapez | Entrée |
| --- | --- |
| le nom d'une application | l'ouvre, en administrateur avec `Ctrl+Maj+Entrée` |
| le titre d'une fenêtre ouverte | y va, où qu'elle soit |
| ce que Reka sait faire (« plein écran ») | le fait ; le raccourci est rappelé à droite |
| un calcul (`1920/3`, `15% * 80`) | copie le résultat |
| une adresse (`github.com`) | l'ouvre dans le navigateur |
| n'importe quoi d'autre | l'exécute, ou le cherche sur le web |

## Vue d'ensemble

`Win+O` recule jusqu'à montrer tous les workspaces de chaque écran, l'un au-dessus de
l'autre, avec l'image de leurs fenêtres en direct : une vidéo continue de tourner.

| Clavier et souris | Action |
| --- | --- |
| flèches, ou `H` `J` `K` `L` | choisir une fenêtre |
| `Tab`, `Page suivante` / `précédente`, molette | choisir un workspace |
| `Entrée`, `Espace`, `Win+O`, ou un clic | y aller |
| `1` … `9` | aller à ce workspace |
| glisser une fenêtre | l'envoyer dans un autre workspace |
| `Suppr`, ou clic molette | la fermer |
| `Échap`, ou un clic à côté | revenir où l'on était |

Les raccourcis habituels marchent aussi, sur la fenêtre choisie. Le dernier workspace est
vide : y glisser une fenêtre en crée un nouveau.

## Barre d'état

Elle est comprise dans `reka.exe` et réserve sa place : les fenêtres agrandies s'arrêtent
en dessous. Elle s'efface devant les jeux et les vidéos en plein écran.

| Module | Souris |
| --- | --- |
| Workspaces | clic : y aller ; molette : précédent, suivant ; clic droit : menu de Reka |
| Scratchpad, s'il contient quelque chose | clic : le montrer ou le cacher |
| Icônes des fenêtres | clic : y aller, même si elle est réduite ; clic molette : fermer |
| Musique | précédent, lecture ou pause, suivant ; clic sur le titre : ouvrir le lecteur |
| Volume | clic : couper le son ; molette : régler ; clic droit : volume de chaque application |
| Processeur, mémoire | clic : gestionnaire des tâches |
| Réseau, et débit s'il est demandé | clic : paramètres réseau |
| Place libre sur le disque, si elle est demandée | clic : stockage |
| Heure | clic : calendrier, avec les numéros de semaine |
| Marche/arrêt | clic : verrouiller, mettre en veille, redémarrer, éteindre |

« Rester éveillé », dans ce dernier menu, empêche l'écran de s'éteindre et l'ordinateur de se
mettre en veille. Une tasse apparaît alors dans la barre : un clic dessus y met fin.

Le lecteur (`Win+M`) montre la pochette et la position dans le morceau, qui se change d'un
clic ou en la faisant glisser. Au clavier : espace pour la pause, flèches pour changer de
morceau.

Pendant la musique, de petites barres suivent les graves et les aigus à côté du titre. Elles
viennent du son lui-même, qui n'est écouté que pendant ce temps, et jamais enregistré.
`visualizer = false` les retire.

La musique vient de la même source que les contrôles multimédias de Windows. Spotify et
les navigateurs s'y annoncent ; un lecteur qui ne le fait pas, comme VLC 3, n'apparaît pas.

Le panneau du volume (`Win+Ctrl+V`) règle chaque application séparément et envoie le son vers
une autre sortie. Glisser le curseur, tourner la molette au-dessus ou utiliser les flèches ;
un clic sur l'icône, ou `M`, coupe le son.

La section `[bar]` de la configuration choisit les modules, leur ordre, la position (haut ou
bas), les couleurs, la police et le format de l'heure. Un module peut aussi montrer ce qu'écrit
une commande, comme la météo :

```toml
[bar]
right = ["custom:meteo", "traffic", "disk", "volume", "clock", "power"]

[bar.custom.meteo]
command = 'curl -s "https://wttr.in/Paris?format=%t"'
interval = 900
label = "Paris"
```

Pour se passer de la barre :

```toml
[bar]
enabled = false
```

La barre des tâches de Windows reste en place, sauf avec `hide-taskbar = true` : les fenêtres
prennent alors toute la hauteur de l'écran. `Win+Maj+B` la montre et la masque à tout moment.
Elle revient telle qu'elle était dès que Reka s'arrête, même brutalement.

## Configuration

`%USERPROFILE%\.config\reka\config.toml`, créé et commenté au premier lancement
([contenu](config/default.toml)). En cas d'erreur, Reka l'affiche et garde la
configuration précédente.

`theme = "nord"` recolore tout d'un coup. Seize thèmes sont fournis : Catppuccin (mocha,
macchiato, frappe, latte), Dracula, Everforest, Gruvbox (sombre et clair), Kanagawa, Nord,
OLED, One Dark, Rosé Pine (sombre et clair), Solarized et Tokyo Night. Deux autres,
`wallpaper` et `wallpaper-light`, prennent les couleurs du fond d'écran et le suivent quand il
change. `Win+Ctrl+T` les montre tous : chacun s'essaie en direct, `Entrée` garde celui qui
est choisi et l'écrit dans le fichier. Chaque couleur peut ensuite être remplacée dans
`[bar]` et `[border]`.

Une nouvelle version de Reka n'efface jamais vos réglages. Elle ajoute seulement ses nouveaux
raccourcis, si leurs touches sont libres.

```powershell
rekactl check            # vérifie le fichier
rekactl actions          # liste les actions utilisables
rekactl get bar          # ce que la barre affiche
rekactl get windows      # titre, exécutable et classe de chaque fenêtre, pour les règles
rekactl get theme        # les couleurs du thème, pour les donner à d'autres programmes
rekactl focus-workspace 3
```

## Limites

Windows ne permet pas de remplacer son compositeur (DWM), au contraire de Linux avec
Wayland. Reka déplace les fenêtres, il ne les dessine pas. En conséquence :

- Pas de flou ni d'ombres. L'arrondi des bordures se règle, mais Windows 11 ne propose
  pour les fenêtres elles-mêmes que le sien ou des coins carrés (`radius = 0`).
- Les déplacements sont animés, pas les redimensionnements.
- Avec plusieurs écrans, une colonne qui dépasserait sur l'écran voisin est masquée au
  lieu d'être coupée.
- Une application lancée en administrateur ne peut être gérée que si Reka l'est aussi.
  Quand elle a le focus, les raccourcis ne marchent pas non plus.
- Une fenêtre qui s'ouvre sans que Windows lui donne le premier plan (une application
  lente à démarrer pendant que vous écrivez ailleurs, par exemple) prend sa place dans
  les tuiles, mais pas le focus. Elle peut donc attendre hors de la vue.
- `Win+L` verrouille toujours la session : Windows ne laisse personne l'intercepter.
- Les bureaux virtuels de Windows font double emploi. Une fenêtre envoyée sur un autre
  bureau virtuel est oubliée par Reka jusqu'à son retour.
- Masquer les fenêtres passe par une interface interne de l'Explorateur. Si elle
  disparaissait d'une future version, Reka les déplacerait hors de l'écran à la place.

En cas de problème, le journal est dans `%LOCALAPPDATA%\reka\reka.log`. La variable
`REKA_LOG=debug` (ou `trace`) le rend plus bavard.

## Développement

| Crate | Rôle |
| --- | --- |
| `crates/reka-core` | toute la logique, sans Win32 : dispositions, workspaces, focus, configuration |
| `crates/reka` | la partie Win32 : `reka.exe` et `rekactl.exe` |

```powershell
cargo test -p reka-core                              # logique et fuzzing, sur tout système
cargo run -p reka --example gallery -- <dossier>     # dessine l'interface dans des images
cargo build -p reka --example testwin                # fenêtre utilisée par la suite :
cargo test -p reka --test e2e -- --test-threads=1    # pilote le vrai Reka ; ne touchez à rien
```

Pour publier une version : changer `version` dans `Cargo.toml`, puis pousser le tag
correspondant (`v0.3.0`) ou créer la release sur GitHub. La CI y ajoute les exécutables si
tous les tests passent.

Un second workflow, `Son et images`, refait les tests de musique et de volume avec une carte
son virtuelle, puis se sert de Reka avec de vraies applications et en prend des captures.
