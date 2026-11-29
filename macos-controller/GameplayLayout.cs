using System;

namespace OC2MacPads
{
    internal enum ControllerKind
    {
        Generic,
        PlayStation,
        Nintendo,
        Xbox
    }

    internal static class GameplayLayout
    {
        internal static bool MatchesLegacyJoystick(string joystick, string controller, ControllerKind kind)
        {
            if (string.IsNullOrEmpty(joystick))
                return false;
            const StringComparison Comparison = StringComparison.OrdinalIgnoreCase;
            if (string.Equals(joystick, controller, Comparison))
                return true;

            // Some macOS and Unity versions expose the same controller under these shorter names.
            if (kind == ControllerKind.PlayStation)
                return string.Equals(joystick, "Wireless Controller", Comparison);
            if (kind == ControllerKind.Xbox)
                return string.Equals(joystick, "Xbox Wireless Controller", Comparison)
                    || string.Equals(joystick, "Xbox Series Controller", Comparison)
                    || string.Equals(joystick, "Xbox One Controller", Comparison);
            return false;
        }

        internal static bool ReplacesLegacyJoystick(string joystick, string[] joysticks, string controller,
            ControllerKind kind, int bridgedCount)
        {
            if (!MatchesLegacyJoystick(joystick, controller, kind))
                return false;

            // Names can be shared by a GC controller and a separate Unity-only device.
            int matches = 0;
            foreach (string candidate in joysticks)
            {
                if (MatchesLegacyJoystick(candidate, controller, kind) && ++matches > bridgedCount)
                    return false;
            }
            return matches > 0;
        }

        internal static ControlPadInput.Button Resolve(ControlPadInput.Button original, AmbiPadButton action,
            PadSide side, ControllerKind kind, bool switchLayout)
        {
            if (!switchLayout || side != PadSide.Both || (kind != ControllerKind.PlayStation && kind != ControllerKind.Xbox))
                return original;

            switch (action)
            {
                case AmbiPadButton.One:
                    return ControlPadInput.Button.B; // Pick up / drop (right)
                case AmbiPadButton.Two:
                    return ControlPadInput.Button.Y; // Chop / throw (top)
                case AmbiPadButton.Three:
                    return ControlPadInput.Button.A; // Dash (bottom)
                case AmbiPadButton.Four:
                    return ControlPadInput.Button.X; // Emotes (left)
                default:
                    return original;
            }
        }
    }
}
