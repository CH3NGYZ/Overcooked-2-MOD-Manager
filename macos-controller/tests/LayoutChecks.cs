using System;
using OC2MacPads;

internal static class LayoutChecks
{
    private static int Main()
    {
        Check(AmbiPadButton.One, ControlPadInput.Button.A, ControlPadInput.Button.B);
        Check(AmbiPadButton.Two, ControlPadInput.Button.X, ControlPadInput.Button.Y);
        Check(AmbiPadButton.Three, ControlPadInput.Button.B, ControlPadInput.Button.A);
        Check(AmbiPadButton.Four, ControlPadInput.Button.Y, ControlPadInput.Button.X);
        Check(AmbiPadButton.Confirm, ControlPadInput.Button.A, ControlPadInput.Button.A);
        Check(AmbiPadButton.Cancel, ControlPadInput.Button.B, ControlPadInput.Button.B);
        Check(AmbiPadButton.Start, ControlPadInput.Button.Start, ControlPadInput.Button.Start);
        var sameDevice = new[] {
            GameplayLayout.MatchesLegacyJoystick("DualSense Wireless Controller", "dualsense wireless controller", ControllerKind.PlayStation),
            GameplayLayout.MatchesLegacyJoystick("Wireless Controller", "DualSense Wireless Controller", ControllerKind.PlayStation),
            GameplayLayout.MatchesLegacyJoystick("Xbox Wireless Controller", "Controller", ControllerKind.Xbox),
            GameplayLayout.MatchesLegacyJoystick("Controller", "Controller", ControllerKind.Xbox),
        };
        var otherDevice = new[] {
            GameplayLayout.MatchesLegacyJoystick("Third Party Gamepad", "Controller", ControllerKind.Xbox),
            GameplayLayout.MatchesLegacyJoystick("Wireless Controller", "USB Gamepad", ControllerKind.Generic),
            GameplayLayout.MatchesLegacyJoystick("", "Controller", ControllerKind.Xbox),
        };
        if (Array.Exists(sameDevice, match => !match) || Array.Exists(otherDevice, match => match))
            throw new InvalidOperationException("Legacy joystick filtering did not preserve unrelated devices.");
        var ambiguous = new[] { "Controller", "Controller" };
        if (GameplayLayout.ReplacesLegacyJoystick("Controller", ambiguous, "Controller", ControllerKind.Xbox, 1))
            throw new InvalidOperationException("Indistinguishable controllers must keep their legacy input.");
        if (!GameplayLayout.ReplacesLegacyJoystick("Controller", ambiguous, "Controller", ControllerKind.Xbox, 2))
            throw new InvalidOperationException("Matching counts must support two controllers of the same model.");
        var mixed = new[] { "Third Party Gamepad", "Xbox Wireless Controller" };
        if (!GameplayLayout.ReplacesLegacyJoystick("Xbox Wireless Controller", mixed, "Controller", ControllerKind.Xbox, 1))
            throw new InvalidOperationException("The identified Xbox duplicate was not suppressed.");
        Console.WriteLine("Controller layout checks passed.");
        return 0;
    }

    private static void Check(AmbiPadButton action, ControlPadInput.Button original, ControlPadInput.Button switched)
    {
        AssertEqual(switched, GameplayLayout.Resolve(original, action, PadSide.Both, ControllerKind.PlayStation, true));
        AssertEqual(switched, GameplayLayout.Resolve(original, action, PadSide.Both, ControllerKind.Xbox, true));
        AssertEqual(original, GameplayLayout.Resolve(original, action, PadSide.Both, ControllerKind.PlayStation, false));
        AssertEqual(original, GameplayLayout.Resolve(original, action, PadSide.Right, ControllerKind.Xbox, true));
        AssertEqual(original, GameplayLayout.Resolve(original, action, PadSide.Both, ControllerKind.Nintendo, true));
        AssertEqual(original, GameplayLayout.Resolve(original, action, PadSide.Both, ControllerKind.Generic, true));
    }

    private static void AssertEqual(ControlPadInput.Button expected, ControlPadInput.Button actual)
    {
        if (expected != actual)
            throw new InvalidOperationException("Expected " + expected + ", got " + actual);
    }
}
