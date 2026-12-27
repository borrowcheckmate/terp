// The pins of the nRF52840 and what is on them: the battery, an empty I²C bus, and the thermometer inside.
using System;
using Antmicro.Renode.Core;
using Antmicro.Renode.Peripherals.Bus;
using Antmicro.Renode.Peripherals.GPIOPort;

namespace Antmicro.Renode.Peripherals.Terp
{
    /// The pins of one port. Remembers in LATCH which pins had the level that SENSE waits for,
    /// which Renode's own leaves out and embassy waits on.
    public class NordicPins : BaseGPIOPort, IDoubleWordPeripheral, IKnownSize
    {
        public NordicPins(IMachine machine) : base(machine, 32)
        {
        }

        public override void Reset()
        {
            base.Reset();
            output = direction = latch = 0;
            Array.Clear(config, 0, config.Length);
        }

        public override void OnGPIO(int number, bool value)
        {
            base.OnGPIO(number, value);
            Sense();
        }

        public uint ReadDoubleWord(long offset)
        {
            switch(offset)
            {
            case 0x04:
            case 0x08:
            case 0x0C:
                return output;
            case 0x10:
                return Input;
            case 0x14:
            case 0x18:
            case 0x1C:
                return direction;
            case 0x20:
                return latch;
            }
            return offset >= 0x200 && offset < 0x280 ? config[(offset - 0x200) / 4] : 0;
        }

        public void WriteDoubleWord(long offset, uint value)
        {
            switch(offset)
            {
            case 0x04:
                output = value;
                break;
            case 0x08:
                output |= value;
                break;
            case 0x0C:
                output &= ~value;
                break;
            case 0x14:
                direction = value;
                break;
            case 0x18:
                direction |= value;
                break;
            case 0x1C:
                direction &= ~value;
                break;
            case 0x20:
                latch &= ~value;
                break;
            default:
                if(offset >= 0x200 && offset < 0x280)
                {
                    var pin = (int)(offset - 0x200) / 4;
                    config[pin] = value;
                    direction = (direction & ~(1u << pin)) | ((value & 1) << pin);
                }
                break;
            }
            for(var i = 0; i < 32; i++)
            {
                if((direction & (1u << i)) != 0)
                {
                    Connections[i].Set((output & (1u << i)) != 0);
                }
            }
            Sense();
        }

        public long Size => 0x300;

        /// A pin has the level it waits for.
        public event Action Detected;

        private uint Input
        {
            get
            {
                var levels = 0u;
                for(var i = 0; i < 32; i++)
                {
                    levels |= State[i] ? 1u << i : 0;
                }
                return levels;
            }
        }

        private void Sense()
        {
            var levels = Input;
            for(var i = 0; i < 32; i++)
            {
                var sense = (config[i] >> 16) & 3;
                var level = (levels & (1u << i)) != 0;
                latch |= (sense == 2 && level) || (sense == 3 && !level) ? 1u << i : 0;
            }
            if(latch != 0)
            {
                Detected?.Invoke();
            }
        }

        private uint output;
        private uint direction;
        private uint latch;
        private readonly uint[] config = new uint[32];
    }

    /// GPIOTE, of which the firmware only uses the event of the pins that sense.
    public class NordicPinEvents : NordicBlock
    {
        public NordicPinEvents(IMachine machine, NordicPins port0, NordicPins port1) : base(machine)
        {
            port0.Detected += () => Event(0x17C);
            port1.Detected += () => Event(0x17C);
        }
    }

    /// The analog input, with the battery on it.
    public class NordicAnalog : NordicBlock
    {
        public NordicAnalog(IMachine machine) : base(machine)
        {
        }

        /// The result of a 12-bit conversion.
        public short Sample { get; set; } = 2660;

        protected override void Task(long offset)
        {
            switch(offset)
            {
            case 0x00:
                Event(0x100);
                break;
            case 0x04:
                var bytes = BitConverter.GetBytes(Sample);
                for(var i = 0u; i < Values[0x630 / 4]; i++)
                {
                    Machine.GetSystemBus(this).WriteBytes(bytes, Values[0x62C / 4] + i * 2);
                }
                Values[0x634 / 4] = Values[0x630 / 4];
                Event(0x104);
                break;
            case 0x08:
                Event(0x114);
                break;
            case 0x0C:
                Event(0x110);
                break;
            }
        }
    }

    /// An I²C bus with nothing on it: no address is answered.
    public class NordicEmptyBus : NordicBlock
    {
        public NordicEmptyBus(IMachine machine) : base(machine)
        {
        }

        protected override void Task(long offset)
        {
            switch(offset)
            {
            case 0x00:
            case 0x08:
                Values[0x4C4 / 4] = 2;
                Event(0x124);
                break;
            case 0x14:
                Event(0x104);
                break;
            }
        }

        protected override void Set(long offset, uint value)
        {
            if(offset == 0x4C4)
            {
                Values[offset / 4] &= ~value;
                return;
            }
            base.Set(offset, value);
        }
    }

    /// The thermometer in the chip.
    public class NordicThermometer : NordicBlock
    {
        public NordicThermometer(IMachine machine) : base(machine)
        {
        }

        protected override void Task(long offset)
        {
            if(offset == 0)
            {
                Values[0x508 / 4] = 21 * 4;
                Event(0x100);
            }
        }
    }
}
