// The parts of the nRF52840 that Renode has no model for, or one without what the firmware relies on.
using System;
using System.Linq;
using Antmicro.Renode.Core;
using Antmicro.Renode.Logging;
using Antmicro.Renode.Peripherals.Bus;
using Antmicro.Renode.Peripherals.Timers;

namespace Antmicro.Renode.Peripherals.Terp
{
    /// Tasks from 0x000, events from 0x100, INTENSET at 0x304 and INTENCLR at 0x308, as in every Nordic peripheral.
    public abstract class NordicBlock : IDoubleWordPeripheral, IKnownSize
    {
        protected NordicBlock(IMachine machine)
        {
            Machine = machine;
            IRQ = new GPIO();
        }

        public virtual void Reset()
        {
            Array.Clear(Values, 0, Values.Length);
            enabled = 0;
            Update();
        }

        public uint ReadDoubleWord(long offset)
        {
            return offset >= 0x300 && offset <= 0x308 ? enabled : Get(offset);
        }

        public void WriteDoubleWord(long offset, uint value)
        {
            if(offset == 0x300)
            {
                enabled = value;
            }
            else if(offset == 0x304)
            {
                enabled |= value;
            }
            else if(offset == 0x308)
            {
                enabled &= ~value;
            }
            else if(offset < 0x100)
            {
                if(value != 0)
                {
                    Task(offset);
                }
            }
            else
            {
                Set(offset, value);
            }
            Update();
        }

        public long Size => 0x1000;

        public GPIO IRQ { get; }

        protected virtual void Task(long offset)
        {
        }

        protected virtual uint Get(long offset)
        {
            return Values[offset / 4];
        }

        protected virtual void Set(long offset, uint value)
        {
            Values[offset / 4] = value;
        }

        protected void Event(long offset)
        {
            Values[offset / 4] = 1;
            Update();
        }

        protected readonly IMachine Machine;
        protected readonly uint[] Values = new uint[0x400];

        private void Update()
        {
            var active = false;
            for(var i = 0; i < 32; i++)
            {
                active |= (enabled & (1u << i)) != 0 && Values[0x40 + i] != 0;
            }
            IRQ.Set(active);
        }

        private uint enabled;
    }

    /// POWER and CLOCK. Keeps GPREGRET, GPREGRET2 and RESETREAS over a reset, as the chip does.
    public class NordicPower : NordicBlock
    {
        public NordicPower(IMachine machine) : base(machine)
        {
        }

        public override void Reset()
        {
            base.Reset();
            reason |= nextReason;
            nextReason = SoftReset;
            Resets++;
            if(retained[0] != 0)
            {
                // The bootloader stays in the update mode that this value asks for.
                Machine.LocalTimeSource.ExecuteInNearestSyncedState(_ => Machine.SystemBus.GetCPUs().First().IsHalted = true);
            }
            if(UsbPlugged)
            {
                Event(0x11C);
                Event(0x124);
            }
        }

        /// Forgets what a power cut makes the chip forget.
        public void Cut()
        {
            reason = 0;
            nextReason = 0;
            retained[0] = retained[1] = 0;
        }

        /// The next reset is one of the watchdog.
        public void Watchdog()
        {
            nextReason = 2;
            WatchdogResets++;
        }

        public bool UsbPlugged { get; set; } = true;
        public uint Resets { get; private set; }
        public uint WatchdogResets { get; private set; }
        /// What the bootloader finds: 0xA8 asks for the update mode over Bluetooth.
        public uint Retained => retained[0];

        protected override void Task(long offset)
        {
            switch(offset)
            {
            case 0x00:
                highClock = true;
                Event(0x100);
                break;
            case 0x04:
                highClock = false;
                break;
            case 0x08:
                lowClock = true;
                Event(0x104);
                break;
            case 0x0C:
                lowClock = false;
                break;
            }
        }

        protected override uint Get(long offset)
        {
            switch(offset)
            {
            case 0x400:
                return reason;
            case 0x40C:
                return highClock ? 0x10001u : 0;
            case 0x418:
                return lowClock ? 0x10001u : 0;
            case 0x438:
                return UsbPlugged ? 3u : 0;
            case 0x51C:
                return retained[0];
            case 0x520:
                return retained[1];
            default:
                return base.Get(offset);
            }
        }

        protected override void Set(long offset, uint value)
        {
            switch(offset)
            {
            case 0x400:
                reason &= ~value;
                break;
            case 0x51C:
                retained[0] = value & 0xFF;
                break;
            case 0x520:
                retained[1] = value & 0xFF;
                break;
            default:
                base.Set(offset, value);
                break;
            }
        }

        private const uint SoftReset = 4;
        private uint reason;
        private uint nextReason = SoftReset;
        private bool highClock;
        private bool lowClock;
        private readonly uint[] retained = new uint[2];
    }

    /// The watchdog. Goes on through a soft reset, which Renode's own stops at.
    public class NordicWatchdog : NordicBlock
    {
        public NordicWatchdog(IMachine machine, NordicPower power) : base(machine)
        {
            timer = new LimitTimer(machine.ClockSource, 32768, this, "watchdog", 0xFFFFFFFF, enabled: false, eventEnabled: true);
            timer.LimitReached += () =>
            {
                this.Log(LogLevel.Warning, "The watchdog resets the board");
                Stop();
                power.Watchdog();
                machine.RequestReset();
            };
        }

        public override void Reset()
        {
        }

        public void Stop()
        {
            timer.Enabled = false;
            base.Reset();
        }

        protected override void Task(long offset)
        {
            if(offset == 0 && !timer.Enabled)
            {
                Reload();
                timer.Enabled = true;
            }
        }

        protected override uint Get(long offset)
        {
            return offset == 0x400 ? (timer.Enabled ? 1u : 0) : base.Get(offset);
        }

        protected override void Set(long offset, uint value)
        {
            if(offset >= 0x600 && offset < 0x620)
            {
                if(value == 0x6E524635)
                {
                    Reload();
                }
                return;
            }
            // CRV, RREN and CONFIG can't change while it runs.
            if(!timer.Enabled)
            {
                base.Set(offset, value);
            }
        }

        private void Reload()
        {
            timer.Limit = Math.Max(Values[0x504 / 4], 0xF) + 1;
            timer.ResetValue();
        }

        private readonly LimitTimer timer;
    }

    /// Erases and writes flash as the chip does: an erase sets all bits of a page, a write only clears bits.
    public class NordicFlash : NordicBlock
    {
        public NordicFlash(IMachine machine, NordicPower power) : base(machine)
        {
            this.power = power;
        }

        public override void Reset()
        {
            base.Reset();
            before = null;
            if(cut)
            {
                // The memory doesn't survive it either.
                cut = false;
                var noise = new byte[0x40000];
                Array.Fill(noise, (byte)0x5A);
                Machine.GetSystemBus(this).WriteBytes(noise, 0x20000000);
            }
        }

        /// Cuts the power after this many more erases and writes. Zero is never.
        public uint CutAfter { get; set; }
        public uint Cuts { get; private set; }
        public uint Changes { get; private set; }
        /// Writes that needed a bit to go from 0 to 1, which only an erase does.
        public uint BadWrites { get; private set; }

        protected override uint Get(long offset)
        {
            return offset == 0x400 || offset == 0x408 ? 1 : base.Get(offset);
        }

        protected override void Set(long offset, uint value)
        {
            base.Set(offset, value);
            var bus = Machine.GetSystemBus(this);
            if(offset == 0x504)
            {
                if(before != null)
                {
                    var after = bus.ReadBytes(SettingsStart, SettingsSize);
                    for(var i = 0; i < SettingsSize; i++)
                    {
                        if((after[i] & ~before[i]) != 0)
                        {
                            BadWrites++;
                        }
                        after[i] = cut ? before[i] : (byte)(after[i] & before[i]);
                    }
                    bus.WriteBytes(after, SettingsStart);
                    Changed();
                }
                before = value == 1 ? bus.ReadBytes(SettingsStart, SettingsSize) : null;
            }
            else if(offset == 0x508 && Values[0x504 / 4] == 2 && !cut)
            {
                var page = new byte[0x1000];
                Array.Fill(page, (byte)0xFF);
                bus.WriteBytes(page, value & ~0xFFFu);
                Changed();
            }
        }

        private void Changed()
        {
            Changes++;
            if(CutAfter > 0 && --CutAfter == 0)
            {
                this.Log(LogLevel.Warning, "The power is cut after a change of the flash");
                Cuts++;
                // The processor goes on for a moment, but nothing it writes lands.
                cut = true;
                power.Cut();
                Machine.RequestReset();
            }
        }

        private const uint SettingsStart = 0xEA000;
        private const int SettingsSize = 0xA000;
        private readonly NordicPower power;
        private byte[] before;
        private bool cut;
    }
}
