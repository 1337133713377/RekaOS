Gestionnaire de fenêtres en tuiles pour Windows 10 et 11 (64 bits), dans l'esprit de niri et Hyprland.

## Nouveau : la barre d'état

En haut de chaque écran : workspaces, titre de la fenêtre, musique en cours avec ses boutons (Spotify, navigateurs…), processeur, mémoire, réseau, volume, batterie et heure. `Win+B` la masque, la section `[bar]` de la configuration la règle.

Si vous aviez déjà une version précédente : quittez Reka (`Win+Maj+E`), puis remplacez `reka.exe`. Votre configuration est gardée, et la barre apparaît avec ses réglages par défaut. Pour avoir aussi le raccourci, ajoutez `"Mod+B" = "toggle-bar"` dans `[binds]`.

## Installer

Téléchargez **`reka.exe`** ci-dessous et double-cliquez dessus. Il n'y a rien d'autre à installer.

**Pour quitter : `Win+Maj+E`.** Toutes les fenêtres reprennent alors leur place d'origine.

`rekactl.exe` est facultatif : il pilote Reka en ligne de commande et peut le lancer à chaque ouverture de session (`.\rekactl.exe autostart on`). Gardez-le dans le même dossier que `reka.exe`.

Le programme n'est pas signé : Windows peut afficher un avertissement au premier lancement, ou le bloquer si Smart App Control est activé.

## À savoir

Reka est jeune. Il est testé automatiquement sur Windows Server 2022 et 2025, mais pas encore sur des PC Windows 10 ou 11 du quotidien, ni avec plusieurs écrans.

Raccourcis, configuration et limites : voir le [README](https://github.com/1337133713377/RekaOS#readme). En cas de problème, le journal est dans `%LOCALAPPDATA%\reka\reka.log`.
