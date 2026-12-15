// Full-screen transparent layer, either above normal windows (LayerTop) or
// behind them, just above the wallpaper and desktop icons (LayerBottom).
// Input only reaches it where stickmen.py sets the mask (on the figures).
import QtQuick
import QtQuick.Window
import org.kde.layershell 1.0 as LayerShell

Window {
    visible: false
    color: "transparent"
    title: "Stickmen"
    // set from stickmen.py: LayerShell.Window.LayerTop (2) or LayerBottom (1)
    property int stickLayer: LayerShell.Window.LayerTop
    flags: Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus

    LayerShell.Window.scope: "stickmen"
    LayerShell.Window.layer: stickLayer
    LayerShell.Window.anchors: LayerShell.Window.AnchorTop | LayerShell.Window.AnchorBottom
                               | LayerShell.Window.AnchorLeft | LayerShell.Window.AnchorRight
    LayerShell.Window.exclusionZone: -1
    LayerShell.Window.keyboardInteractivity: LayerShell.Window.KeyboardInteractivityNone
}
