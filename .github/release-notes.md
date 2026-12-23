Gestionnaire de fenêtres en tuiles pour Windows 10 et 11 (64 bits), dans l'esprit de niri et Hyprland.

## Nouveau

**Musique**
- Un lecteur (`Win+M`) avec la pochette, les boutons et la position dans le morceau, que l'on peut faire glisser.
- Des barres qui suivent le son dans la barre d'état, comme cava. Il n'est écouté que pendant la musique, et jamais enregistré.
- Le volume de chaque application et le choix de la sortie (`Win+Ctrl+V`, ou clic droit sur le volume).

**Fenêtres**
- Une troisième disposition, `master` : une grande fenêtre, et les autres empilées à côté. `Win+Y` passe de l'une à l'autre.
- `Win` + souris : déplacer (clic gauche), redimensionner (clic droit), changer de workspace (molette).
- En option, la souris va dans la fenêtre que l'on choisit au clavier (`mouse-follows-focus`), ce qui est pratique avec plusieurs écrans.

**Se déplacer**
- `Win+D` : un lanceur d'applications, de fenêtres et d'actions, qui calcule aussi.
- `Win+O` ou `Win+Tab` : tous les workspaces de loin, avec leurs fenêtres en direct.
- `Win+S` : le scratchpad, un workspace qui descend par-dessus les autres.
- Les workspaces glissent l'un vers l'autre, et peuvent avoir un nom.
- `Win+F1` : tous les raccourcis, aussi affichés au premier lancement.

**Apparence**
- Seize thèmes, et deux tirés du fond d'écran, à essayer en direct avec `Win+Ctrl+T`.
- Des bordures épaisses, arrondies et en dégradé, y compris sur Windows 10.

**Barre d'état**
- Les icônes des fenêtres, un calendrier, un menu marche/arrêt, la place sur le disque, le débit du réseau, et ce qu'écrivent vos propres commandes.
- `Win+Maj+B` masque la barre des tâches de Windows. Elle revient toujours quand Reka s'arrête.

Et une icône près de l'horloge, avec un menu pour tout ce qui n'a pas de raccourci.

## Mettre à jour

Quittez Reka (`Win+Maj+E`), remplacez `reka.exe`, relancez-le. Votre configuration est gardée, et les nouveaux raccourcis s'y ajoutent si leurs touches sont libres.

`Win+D`, `Win+S`, `Win+M` et `Win+Tab` font maintenant autre chose que dans Windows. Pour en rendre un à Windows, écrivez `"Mod+S" = "none"` dans `[binds]`.

## Installer

Téléchargez **`reka.exe`** ci-dessous et double-cliquez dessus. Il n'y a rien d'autre à installer.

**Pour quitter : `Win+Maj+E`.** Toutes les fenêtres reprennent alors leur place d'origine.

`rekactl.exe` est facultatif : c'est la ligne de commande. Gardez-le dans le même dossier que `reka.exe`.

Le programme n'est pas signé : Windows peut afficher un avertissement au premier lancement, ou le bloquer si Smart App Control est activé.

## À savoir

Chaque version est testée automatiquement sur Windows Server 2022 et 2025, avec une carte son virtuelle pour la musique et le volume. Elle ne l'a pas encore été sur un PC du quotidien, avec Spotify, ni avec plusieurs vrais écrans.

Raccourcis, configuration et limites : voir le [README](https://github.com/1337133713377/RekaOS#readme). En cas de problème, le journal est dans `%LOCALAPPDATA%\reka\reka.log`.
