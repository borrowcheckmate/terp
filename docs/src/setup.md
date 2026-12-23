<iframe src="tools/setup.html" title="Set up a Terp repeater" style="width: 100%; height: 90rem; border: 0"
  onload="const page = this.contentDocument; page.querySelector('.unfinished').hidden = true; new ResizeObserver(() => { this.style.height = page.body.offsetHeight + 'px' }).observe(page.body)"></iframe>

[Open the form on its own](https://borrowcheckmate.github.io/terp/tools/setup.html)

## Change a repeater that already runs Terp

Connect it with a USB cable, fill in the form and open **Or change a repeater that already runs Terp** at the bottom. This needs Chrome or Edge on a computer. The repeater keeps its identity, and whatever you leave empty stays as it was. Its regions stay too, unless there are commands in step 6: then it gets exactly those. The page checks what the repeater saved and restarts it. This has not been tried on a real board yet.

## Dutch regions

A repeater only passes on messages for its [regions](settings.md#regions). In step 6 of the form, type your town or village, or leave it empty to use the location you filled in, and click **Suggest regions**. The commands appear in the field below, where you can change them. Nothing about your place is sent anywhere.

The suggestion is this project's own estimate of the [codes used on the Dutch mesh](https://meshwiki.nl/wiki/Regio_en_scope): the country, your province (and a neighbouring one close by), the nearest one or two city regions, `nl-noord` in the north, your municipality, your place and your safety region. It can differ from what your neighbours use, so ask them. A location just across the border may still get Dutch regions.

The place names and positions are from PDOK (BAG, public domain), the safety regions from CBS (CC BY 4.0) and the place codes from [GeoNames](https://www.geonames.org) ([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)).
