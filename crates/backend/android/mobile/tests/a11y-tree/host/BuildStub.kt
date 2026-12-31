// The layoutlib ships without `android.os.Build`.

package android.os

object Build {
    object VERSION {
        const val SDK_INT = 36
    }

    object VERSION_CODES {
        const val M = 23
        const val O = 26
        const val P = 28
        const val Q = 29
        const val R = 30
        const val S = 31
        const val TIRAMISU = 33
    }
}
