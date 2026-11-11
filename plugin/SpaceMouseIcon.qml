import QtQuick
import QtQuick.Shapes

// Stencil SpaceMouse icon (BC1-final): flared cap with crease, LED ring band,
// domed base, twist arrow above. Paths on a 24x24 viewBox, filled with the
// colour it is given (the bar foreground), so it follows the theme live.
Item {
  id: icon
  property real iconSize: 16
  property color color: "white"
  implicitWidth: iconSize
  implicitHeight: iconSize

  Shape {
    width: 24; height: 24
    scale: icon.iconSize / 24
    transformOrigin: Item.TopLeft
    preferredRendererType: Shape.CurveRenderer
    antialiasing: true

    ShapePath {   // cap, with the crease cut out
      fillColor: icon.color; strokeColor: "transparent"; fillRule: ShapePath.OddEvenFill
      PathSvg { path: "M8 13.1 C8.4 11.1 7.5 9.3 6.9 7.9 Q12 6.5 17.1 7.9 C16.5 9.3 15.6 11.1 16 13.1 Z M11.45 9 h1.1 v2.9 h-1.1 Z" }
    }
    ShapePath {   // LED ring band
      fillColor: icon.color; strokeColor: "transparent"
      PathSvg { path: "M7.3 14.1 H16.7 Q17.3 14.1 17.3 14.7 V14.9 Q17.3 15.5 16.7 15.5 H7.3 Q6.7 15.5 6.7 14.9 V14.7 Q6.7 14.1 7.3 14.1 Z" }
    }
    ShapePath {   // base
      fillColor: icon.color; strokeColor: "transparent"
      PathSvg { path: "M2.5 21.5 C2.5 18.3 4.6 16.5 7 16.5 H17 C19.4 16.5 21.5 18.3 21.5 21.5 Z" }
    }
    ShapePath {   // twist arrow
      fillColor: "transparent"; strokeColor: icon.color; strokeWidth: 1.5; capStyle: ShapePath.RoundCap
      PathSvg { path: "M5.8 4.9 Q11.5 1.3 16.8 3.9" }
    }
    ShapePath {   // arrowhead
      fillColor: icon.color; strokeColor: "transparent"
      PathSvg { path: "M20.3 1.9 L20.2 7.1 L15.2 5.4 Z" }
    }
  }
}
